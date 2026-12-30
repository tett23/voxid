//! Changes and playback of the decks through the player (root ADR 0262).

use super::player_desk::{PlayerDesk, PlayerNews, PlayerState};
use super::*;
use voxid::config::InputSourceKind;
use voxid::engine::{BgmPlaybackPhase, PlaybackSnapshot};
use voxid::player::client::PlayerClient;
use voxid::player::config::DeckSet;
use voxid::player::diff::SplitChange;
use voxid::player::edit::{PlayerEdit, ProfileOp};
use voxid::player::request::PlayerStatus;

const STILL_LOADING: &str = "The audio file is still loading. Try again in a moment.";
/// How long quitting waits for the player to take the last changes.
const LAST_CHANGES_WAIT: Duration = Duration::from_secs(2);

/// A player that the GUI starts when it is needed, with the program that also is the daemon.
pub(super) fn starting_client(config_path: &Path, runtime_dir: &Path) -> PlayerClient {
    let client = PlayerClient::new(config_path, runtime_dir);
    let program = super::ipc::voxid_cli_candidates()
        .into_iter()
        .find(|path| path.is_absolute() && path.is_file());
    match program {
        Some(program) => client.with_program(program),
        None => client,
    }
}

/// Whether `config` has the mixer input of the queue `id`.
fn has_queue_input(config: &VoxidConfig, id: &str) -> bool {
    let mut inputs = config.inputs.iter();
    inputs.any(|input| input.source_kind == InputSourceKind::SeQueue && input.id == id)
}

impl GuiEngineBridge {
    /// Moves on to `next`, which was made from [`Self::config`]: the player gets the changes of the
    /// items, and `daemon` carries out the rest. A new queue reaches the player before its input
    /// reaches the daemon, and a removed one goes after its input.
    pub(super) fn split_change(
        &mut self,
        next: VoxidConfig,
        daemon: impl FnOnce(&mut Self, VoxidConfig) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let Some(player) = &mut self.player else {
            return daemon(self, next);
        };
        next.validate()
            .map_err(|err| EngineError::InvalidConfig(err.to_string()))?;
        let change = SplitChange::between(self.config.shown(), &next);
        let before = player.items().clone();
        player.change(next.active_config_profile.as_deref(), change.edits());
        self.config.set_items(player.items().clone());
        let result = match change.config {
            Some(config) => daemon(self, config),
            None => Ok(()),
        };
        if result.is_err()
            && let Some(player) = &mut self.player
        {
            player.go_back_to(before);
            self.config.set_items(player.items().clone());
        }
        result
    }

    /// Changes the settings of the BGM deck.
    pub(super) fn change_bgm_deck(
        &mut self,
        change: impl FnOnce(&mut BgmDeckConfig),
    ) -> Result<(), EngineError> {
        let mut next = self.config.shown().clone();
        change(&mut next.bgm_deck);
        self.split_change(next, |bridge, next| {
            bridge.config.set(next);
            Ok(())
        })
    }

    /// Has the player play or stop something. Returns before it has.
    pub(super) fn play(&mut self, request: IpcRequest) -> Result<(), EngineError> {
        let is_start = matches!(
            request,
            IpcRequest::BgmPlay { .. }
                | IpcRequest::BgmSwitch { .. }
                | IpcRequest::FoleyPlay { playing: true, .. }
                | IpcRequest::SeEnqueue { .. }
        );
        if is_start {
            self.ensure_daemon_attached()?;
        }
        let path = self.path_to_play(&request);
        let Some(player) = &mut self.player else {
            return Err(EngineError::NotRunning);
        };
        if path.is_some_and(|path| player.is_loading(&path)) {
            return Err(EngineError::Ipc(STILL_LOADING.to_string()));
        }
        player.play(request)
    }

    fn path_to_play(&self, request: &IpcRequest) -> Option<String> {
        let config = self.config.shown();
        let track = |tracks: &[voxid::config::AudioTrackConfig], id: &str| {
            let mut tracks = tracks.iter();
            tracks
                .find(|track| track.id == id)
                .map(|track| track.path.clone())
        };
        match request {
            IpcRequest::BgmPlay { track_id, .. } => {
                let active = config.bgm_deck.active_track_id.as_ref();
                track(&config.bgm_deck.tracks, track_id.as_ref().or(active)?)
            }
            IpcRequest::BgmSwitch { track_id, .. } => track(&config.bgm_deck.tracks, track_id),
            IpcRequest::FoleyPlay {
                track_id,
                playing: true,
            } => track(&config.foley_loops.tracks, track_id),
            IpcRequest::SeEnqueue {
                button_or_asset_id, ..
            } => {
                let mut pads = config.se_buttons.iter();
                pads.find(|pad| pad.id == *button_or_asset_id)
                    .map(|pad| pad.asset_path.clone())
            }
            _ => None,
        }
    }

    /// Sends and receives what is due, and follows it.
    pub(super) fn poll_player(&mut self) -> PlayerNews {
        // `player` is out for as long as the inputs are looked at.
        let Some(mut player) = self.player.take() else {
            return PlayerNews::default();
        };
        // The daemon may still have an input that the screen has not.
        let settled = self.config_of_pending_commit();
        let config = &self.config;
        let has_input = |id: &str| {
            has_queue_input(config, id)
                || settled.is_some_and(|settled| has_queue_input(settled, id))
        };
        let news = player.poll(has_input);
        let was_shown_changed = self.config.set_items(player.items().clone());
        self.player = Some(player);
        if news.refused.is_some() {
            self.drop_inputs_without_queues();
        }
        if news.changed {
            self.merge_player_faults();
        }
        PlayerNews {
            changed: news.changed || was_shown_changed,
            ..news
        }
    }

    /// Takes out the inputs that wait for queues which the player has refused.
    fn drop_inputs_without_queues(&mut self) {
        let Some(settled) = self.config_of_pending_commit() else {
            return;
        };
        let shown = self.config.shown();
        let lost: Vec<String> = shown
            .inputs
            .iter()
            .filter(|input| input.source_kind == InputSourceKind::SeQueue)
            .filter(|input| shown.se_queues.iter().all(|queue| queue.id != input.id))
            .filter(|input| !has_queue_input(settled, &input.id))
            .map(|input| input.id.clone())
            .collect();
        for id in lost {
            if let Ok(next) = edit::remove_device(&self.config, Some(DeviceKind::Input), &id) {
                self.config.set(next);
            }
        }
    }

    /// Whether the daemon has to wait for a queue that the player does not have yet.
    pub(super) fn waits_for_player(&self) -> bool {
        self.player.as_ref().is_some_and(PlayerDesk::adds_queue)
    }

    /// Follows a refusal of the daemon with the queues whose inputs are not as wanted.
    pub(super) fn undo_queues_of_refused_inputs(&mut self) {
        let Some(player) = &mut self.player else {
            return;
        };
        let config = &self.config;
        player.follow_refusal(config.active_config_profile.as_deref(), |id| {
            has_queue_input(config, id)
        });
        self.config.set_items(player.items().clone());
    }

    /// Changes the items of a configuration profile after its file.
    pub(super) fn change_profile_items(&mut self, active: Option<&str>, id: &str, op: ProfileOp) {
        if let Some(player) = &mut self.player {
            let id = id.to_string();
            player.change_profile(active, PlayerEdit::Profile { id, op });
            self.config.set_items(player.items().clone());
        }
    }

    /// Gives the profile `id`, whose file exists, these items.
    pub(super) fn set_profile_items(&mut self, id: &str, decks: &DeckSet) {
        if let Some(player) = &mut self.player {
            player.set_profile(id, decks.clone());
            self.config.set_items(player.items().clone());
        }
    }

    /// Sends the last changes when the GUI quits.
    pub(super) fn finish_player_changes(&mut self) {
        if let Some(player) = &mut self.player
            && player.has_changes()
        {
            player.finish(LAST_CHANGES_WAIT);
        }
    }

    pub(crate) fn player_state(&self) -> Option<PlayerState> {
        self.player.as_ref().map(PlayerDesk::state)
    }

    pub(crate) fn player_status(&self) -> Option<&PlayerStatus> {
        self.player.as_ref().and_then(PlayerDesk::status)
    }

    /// Starts the player after it has ended.
    pub(crate) fn start_player(&mut self) {
        if let Some(player) = &mut self.player {
            player.start();
        }
    }

    /// Whether the player still takes changes or reads files.
    pub(super) fn is_player_busy(&self) -> bool {
        self.player.as_ref().is_some_and(|player| {
            player.has_changes()
                || player
                    .status()
                    .is_some_and(|status| !status.loading.is_empty())
        })
    }

    pub(super) fn is_player_loading(&self, path: &str) -> bool {
        self.player
            .as_ref()
            .is_some_and(|player| player.is_loading(path))
    }

    /// Asks the player for the playback state when `due`, and returns the answer when it has
    /// arrived. Nothing plays without a player.
    pub(super) fn poll_player_playback(
        &mut self,
        due: bool,
    ) -> Option<Result<IpcResponse, EngineError>> {
        let answer = self.player.as_mut()?.poll_playback(due)?;
        Some(match answer {
            Err(EngineError::NotRunning) => Ok(silence()),
            answer => answer,
        })
    }

    pub(super) fn poll_player_queues(&mut self, due: bool) -> Option<Vec<SeQueueStatusEntry>> {
        let counts = self.player.as_mut()?.poll_queues(due)?;
        Some(self.with_queues_of_screen(&counts))
    }

    /// The queues of the screen with `counts` of the player, which may not have all of them.
    pub(crate) fn with_queues_of_screen(
        &self,
        counts: &[SeQueueStatusEntry],
    ) -> Vec<SeQueueStatusEntry> {
        let queues = self.config.shown().se_queues.iter();
        queues
            .map(|queue| {
                let known = counts.iter().find(|entry| entry.queue_id == queue.id);
                SeQueueStatusEntry {
                    queue_id: queue.id.clone(),
                    name: queue.name.clone(),
                    active: known.map_or(0, |entry| entry.active),
                    queued: known.map_or(0, |entry| entry.queued),
                    capacity: queue.max_queue_len,
                    rejected: known.map_or(0, |entry| entry.rejected),
                }
            })
            .collect()
    }

    /// Same as [`Self::poll_player_queues`], but waits for the answer.
    pub(super) fn ask_player_queues(&self) -> Result<Vec<SeQueueStatusEntry>, EngineError> {
        let answer = self.ask_player(&IpcRequest::SeQueueStatus { queue_id: None });
        match answer {
            Ok(IpcResponse::SeQueueStatus(counts)) => Ok(self.with_queues_of_screen(&counts)),
            Ok(_) | Err(EngineError::NotRunning) => Ok(self.with_queues_of_screen(&[])),
            Err(err) => Err(err),
        }
    }

    /// Same as [`Self::poll_player_playback`], but waits for the answer.
    pub(super) fn ask_player_playback(&self) -> Result<IpcResponse, EngineError> {
        match self.ask_player(&IpcRequest::PlaybackStatus) {
            Err(EngineError::NotRunning) => Ok(silence()),
            answer => answer,
        }
    }

    fn ask_player(&self, request: &IpcRequest) -> Result<IpcResponse, EngineError> {
        let player = self.player.as_ref().ok_or(EngineError::NotRunning)?;
        player.client().ask(request, Duration::from_secs(2))
    }

    /// Asks the player what it has now. [`Self::has_player_settled_for_test`] takes the result.
    #[doc(hidden)]
    pub fn ask_player_again_for_test(&mut self) -> Option<u64> {
        let player = self.player.as_mut()?;
        let is_there = player.client().is_running() || player.has_changes();
        is_there.then(|| player.ask_status_again())
    }

    /// Whether the player has every change, has read every file, and has said so.
    #[doc(hidden)]
    #[must_use]
    pub fn has_player_settled_for_test(&self, asked: u64) -> bool {
        let settled = |player: &PlayerDesk| player.has_settled(asked);
        !self.is_player_busy() && self.player.as_ref().is_none_or(settled)
    }

    /// Returns once the player has every change and has read every file, or the reason why it
    /// refused one. For tests that have no ticks.
    #[doc(hidden)]
    pub fn finish_player_changes_for_test(&mut self) -> Result<(), EngineError> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let Some(mut asked) = self.ask_player_again_for_test() else {
            return Ok(());
        };
        loop {
            let was_busy = self.is_player_busy();
            if let Some(message) = self.poll_player().refused {
                return Err(EngineError::Ipc(message));
            }
            if was_busy && !self.is_player_busy() {
                // The faults come with the status after the change.
                asked = self.ask_player_again_for_test().unwrap_or(asked);
            }
            if self.has_player_settled_for_test(asked) {
                return Ok(());
            }
            assert!(
                Instant::now() < deadline,
                "the player never takes the change"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

const fn silence() -> IpcResponse {
    IpcResponse::Playback(PlaybackSnapshot {
        settled: true,
        bgm_phase: BgmPlaybackPhase::Stopped,
        bgm_track_id: None,
        foley_playing: Vec::new(),
    })
}
