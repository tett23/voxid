//! Changes of the deck contents, sent to the attached daemon on a thread of their own, because
//! the daemon answers them only after it has decoded the audio files
//! (docs/adr/0263-send-audio-file-changes-off-ui-thread.md).
//!
//! While one [`DeckCommit`] exists, the configuration of the bridge is that of the screen and may
//! be ahead of the daemon. Setting changes stay in it, stops are held, and every other request is
//! refused. [`GuiEngineBridge::poll_deck_commit`] lays the edits over what the daemon returns.

use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use voxid::config_merge::merge_unsaved;
use voxid::engine::FaultedSourceKind;

use super::daemon_poll::PollKind;
use super::*;

/// How long the daemon may take to decode the files of one commit. It is shown as not responding
/// only after this time.
pub(super) const ANSWER_WAIT_MS: u64 = 60_000;
/// Same as the default of [`PersistentIpcClient`].
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the end of the process waits for the answer to the held stop of the recording.
const EXIT_STOP_WAIT: Duration = Duration::from_secs(1);

const LOADING_MESSAGE: &str = "Audio files are still loading. Try again in a moment.";
const NOT_APPLIED_MESSAGE: &str = "The audio service stopped twice before it finished loading the audio files, so the change was undone.";

/// A stop that was pressed while the daemon could not take it. One per target.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum HeldStop {
    /// `path` is the file that was recorded when the stop was pressed.
    Recording {
        path: Option<String>,
    },
    Bgm {
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    },
    Foley {
        track_id: String,
    },
    SeQueue {
        queue_id: String,
    },
}

impl HeldStop {
    fn has_same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Recording { .. }, Self::Recording { .. })
            | (Self::Bgm { .. }, Self::Bgm { .. }) => true,
            (Self::Foley { track_id: a }, Self::Foley { track_id: b })
            | (Self::SeQueue { queue_id: a }, Self::SeQueue { queue_id: b }) => a == b,
            _ => false,
        }
    }

    const fn is_recording(&self) -> bool {
        matches!(self, Self::Recording { .. })
    }

    fn request(&self) -> IpcRequest {
        match self {
            Self::Recording { .. } => IpcRequest::StopRecording,
            Self::Bgm { mode, fade_seconds } => IpcRequest::BgmStop {
                mode: *mode,
                fade_seconds: *fade_seconds,
            },
            Self::Foley { track_id } => IpcRequest::FoleyPlay {
                track_id: track_id.clone(),
                playing: false,
            },
            Self::SeQueue { queue_id } => IpcRequest::SeClearQueue {
                queue_id: queue_id.clone(),
            },
        }
    }
}

/// End of a held stop.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StopOutcome {
    Stopped(HeldStop),
    RecordingStopped(Box<AudioEngineStatus>),
    Failed { stop: HeldStop, message: String },
}

/// What [`GuiEngineBridge::poll_deck_commit`] found, for the screen to follow.
#[derive(Debug, Default)]
pub(crate) struct DeckCommitNews {
    pub(crate) config_changed: bool,
    /// Why the daemon does not run what was sent. The undo history no longer fits then.
    pub(crate) refused: Option<String>,
    /// The daemon has everything, but `config.toml` could not be written.
    pub(crate) save_error: Option<String>,
    pub(crate) stops: Vec<StopOutcome>,
}

impl DeckCommitNews {
    pub(crate) const fn is_empty(&self) -> bool {
        !self.config_changed
            && self.refused.is_none()
            && self.save_error.is_none()
            && self.stops.is_empty()
    }
}

#[derive(Debug)]
enum DeckCommitOutcome {
    Accepted {
        config: Box<VoxidConfig>,
        revision: Option<u64>,
    },
    Refused {
        message: String,
    },
    /// The daemon may or may not have carried it out.
    Unknown,
}

#[derive(Debug)]
enum DeckCommitState {
    /// `outcome` waits for the held stops and the end of a drag.
    Sent {
        sent: VoxidConfig,
        outcome: Option<DeckCommitOutcome>,
    },
    /// The result is unknown, and no question has been answered since.
    Unknown { sent: VoxidConfig },
    /// The configuration of the daemon has been asked for.
    Reading { sent: VoxidConfig },
}

pub(super) struct DeckCommit {
    /// What the daemon accepted last.
    settled: VoxidConfig,
    /// What the edits started from, when a save for a restart that failed has put them into the
    /// file before the daemon had them.
    base: Option<VoxidConfig>,
    state: DeckCommitState,
    /// The commit repeats one whose result was unknown and which the daemon did not run.
    resent: bool,
    /// `false` when the wait began because the configuration of the daemon was not known.
    sent_any: bool,
    stops: Vec<HeldStop>,
    /// Stops on their way to the daemon.
    sending_stops: Vec<HeldStop>,
    /// A recording stop without an answer. The next `Status` tells whether to send it again.
    unconfirmed_stop: Option<HeldStop>,
    /// Process that the held stops are for.
    daemon_pid: Option<u32>,
    worker: Option<Worker>,
}

impl DeckCommit {
    fn is_in_flight(&self) -> bool {
        matches!(self.state, DeckCommitState::Sent { outcome: None, .. })
    }

    fn has_stops(&self) -> bool {
        !self.stops.is_empty() || !self.sending_stops.is_empty() || self.unconfirmed_stop.is_some()
    }

    fn holds(&self, wanted: impl Fn(&HeldStop) -> bool) -> bool {
        let known = self.stops.iter().chain(&self.sending_stops);
        known.chain(&self.unconfirmed_stop).any(wanted)
    }

    /// Sends the held stops, that of the recording first.
    fn send_stops(&mut self, endpoint: &IpcEndpoint) {
        let mut stops = std::mem::take(&mut self.stops);
        stops.sort_by_key(|stop| !stop.is_recording());
        for stop in stops {
            if self.send(endpoint, Job::Stop(stop.clone())) {
                self.sending_stops.push(stop);
            } else {
                // The next call tries again.
                self.stops.push(stop);
            }
        }
    }

    fn send(&mut self, endpoint: &IpcEndpoint, job: Job) -> bool {
        if self.worker.is_none() {
            self.worker = Worker::spawn(endpoint.clone()).ok();
        }
        self.worker
            .as_ref()
            .is_some_and(|worker| worker.jobs.send(job).is_ok())
    }

    /// Whether `pid` in the lock file is of another daemon than the one that got the commit.
    fn is_replaced_by(&self, pid: Option<u32>) -> bool {
        self.daemon_pid.is_some() && pid.is_some() && self.daemon_pid != pid
    }

    fn drop_stops(&mut self) {
        self.stops.clear();
        self.unconfirmed_stop = None;
    }

    fn sent(&self) -> &VoxidConfig {
        match &self.state {
            DeckCommitState::Sent { sent, .. }
            | DeckCommitState::Unknown { sent }
            | DeckCommitState::Reading { sent } => sent,
        }
    }
}

enum Job {
    Commit(Box<VoxidConfig>),
    Stop(HeldStop),
}

enum JobResult {
    Commit(DeckCommitOutcome),
    Stop(Box<Result<IpcResponse, EngineError>>),
}

/// Ends when it is dropped, or after the answer or the timeout that the thread waits for.
struct Worker {
    jobs: Sender<Job>,
    results: Receiver<JobResult>,
}

impl Worker {
    fn spawn(endpoint: IpcEndpoint) -> std::io::Result<Self> {
        let (jobs, job_rx) = channel::<Job>();
        let (result_tx, results) = channel();
        std::thread::Builder::new()
            .name("voxid-deck-commit".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    // A new client does not repeat its first request.
                    let client = PersistentIpcClient::new(endpoint.clone());
                    let result = match job {
                        Job::Commit(config) => JobResult::Commit(send_commit(client, config)),
                        Job::Stop(stop) => {
                            JobResult::Stop(Box::new({ client }.send(&stop.request())))
                        }
                    };
                    if result_tx.send(result).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { jobs, results })
    }
}

fn send_commit(client: PersistentIpcClient, config: Box<VoxidConfig>) -> DeckCommitOutcome {
    let mut client = client.with_timeouts(Duration::from_millis(ANSWER_WAIT_MS), WRITE_TIMEOUT);
    let request = IpcRequest::CommitConfig {
        config: config.clone(),
    };
    let config = match client.send(&request) {
        Ok(IpcResponse::Config(config)) => Box::new(config.normalized()),
        Ok(IpcResponse::Error { message, .. }) => return DeckCommitOutcome::Refused { message },
        // An older daemon confirms without the configuration.
        Ok(_) => config,
        Err(EngineError::Ipc(_) | EngineError::NotRunning) => return DeckCommitOutcome::Unknown,
        Err(err) => {
            return DeckCommitOutcome::Refused {
                message: err.to_string(),
            };
        }
    };
    let revision = match client.send(&IpcRequest::Status) {
        Ok(IpcResponse::Status(status)) => Some(status.config_revision),
        _ => None,
    };
    DeckCommitOutcome::Accepted { config, revision }
}

/// Whether `next` changes what the decks load or whether they play, which makes the daemon decode
/// files.
fn is_deck_change(current: &VoxidConfig, next: &VoxidConfig) -> bool {
    type Files<'a> = Vec<(&'a str, &'a str)>;
    fn files(cfg: &VoxidConfig) -> (Files<'_>, Files<'_>, Files<'_>) {
        let tracks = |deck: TrackDeck| -> Files<'_> {
            let tracks = deck.tracks(cfg).iter();
            tracks.map(|t| (t.id.as_str(), t.path.as_str())).collect()
        };
        let pads = cfg.se_buttons.iter();
        (
            tracks(TrackDeck::Bgm),
            tracks(TrackDeck::Foley),
            pads.map(|b| (b.id.as_str(), b.asset_path.as_str()))
                .collect(),
        )
    }
    fn inputs(cfg: &VoxidConfig) -> Vec<(&str, bool)> {
        cfg.inputs
            .iter()
            .filter(|input| input.source_kind.is_deck())
            .map(|input| (input.id.as_str(), input.enabled))
            .collect()
    }
    files(current) != files(next) || inputs(current) != inputs(next)
}

/// File of a deck track or an SE pad.
fn deck_item_path<'a>(cfg: &'a VoxidConfig, kind: FaultedSourceKind, id: &str) -> Option<&'a str> {
    let deck = match kind {
        FaultedSourceKind::BgmTrack => TrackDeck::Bgm,
        FaultedSourceKind::FoleyTrack => TrackDeck::Foley,
        FaultedSourceKind::SeButton => {
            let button = cfg.se_buttons.iter().find(|button| button.id == id)?;
            return Some(&button.asset_path);
        }
        _ => return None,
    };
    let track = deck.tracks(cfg).iter().find(|track| track.id == id)?;
    Some(&track.path)
}

/// Lays the difference between `base` and `ours` over `theirs`. When the result would not be
/// valid, `fallback` wins.
fn lay_over(
    base: &VoxidConfig,
    ours: &VoxidConfig,
    theirs: &VoxidConfig,
    fallback: &VoxidConfig,
) -> (VoxidConfig, Vec<String>) {
    merge_unsaved(base, ours, theirs).map_or_else(
        |_| (fallback.normalized(), Vec::new()),
        |merged| (merged.config.normalized(), merged.dropped_keys),
    )
}

impl GuiEngineBridge {
    /// Whether the daemon has not taken all of the screen's configuration yet.
    #[must_use]
    pub const fn is_deck_commit_pending(&self) -> bool {
        self.deck_commit.is_some()
    }

    /// Whether audio files are loading, or their state has not been read back yet.
    pub(crate) const fn is_loading_audio_files(&self) -> bool {
        self.loading_over.is_some()
    }

    /// Whether the file of a deck track or an SE pad has changed and is not known to have loaded.
    pub(crate) fn is_deck_item_loading(&self, kind: FaultedSourceKind, id: &str) -> bool {
        self.loading_over.as_ref().is_some_and(|before| {
            deck_item_path(&self.config, kind, id) != deck_item_path(before, kind, id)
        })
    }

    /// Fails while audio files are loading. An operation that changes something before it sends
    /// its request calls this first.
    pub(crate) fn ensure_not_loading(&self) -> Result<(), EngineError> {
        if self.is_deck_commit_pending() {
            return Err(EngineError::Ipc(LOADING_MESSAGE.to_string()));
        }
        Ok(())
    }

    /// Fails while the daemon is gone or does not respond, when a change would have nowhere to go.
    pub(crate) fn ensure_daemon_attached(&self) -> Result<(), EngineError> {
        self.ensure_daemon_responds()?;
        if self.mode == RuntimeMode::AttachedClient && !self.daemon_lifecycle_state.is_connected() {
            return Err(EngineError::NotRunning);
        }
        Ok(())
    }

    /// Whether changing the configuration to `next` must not wait for the daemon.
    pub(super) fn changes_deck_of_daemon(&self, next: &VoxidConfig) -> bool {
        self.mode == RuntimeMode::AttachedClient
            && self.runtime.is_none()
            && (self.is_deck_commit_pending() || is_deck_change(&self.config, next))
    }

    /// Takes over a valid configuration, and lets the thread send it unless a commit is waiting.
    pub(super) fn commit_in_background(&mut self, next: VoxidConfig) -> Result<(), EngineError> {
        self.ensure_daemon_attached()?;
        if self.is_deck_commit_pending() {
            if self.config != next {
                self.config = next;
                self.mark_dirty();
            }
            return Ok(());
        }
        let settled = self.config.normalized();
        // An earlier request ran out of time, so the daemon is read before anything is sent.
        let is_unknown = self.poll.is_daemon_config_unknown();
        self.poll.postpone_reattach();
        self.loading_over.get_or_insert_with(|| settled.clone());
        self.deck_commit = Some(DeckCommit {
            state: DeckCommitState::Unknown {
                sent: settled.clone(),
            },
            settled: settled.clone(),
            base: None,
            resent: false,
            sent_any: false,
            stops: Vec::new(),
            sending_stops: Vec::new(),
            unconfirmed_stop: None,
            daemon_pid: read_daemon_lock_pid(&self.runtime_dir),
            worker: None,
        });
        self.config = next.clone();
        self.mark_dirty();
        if !is_unknown {
            self.send_deck_commit(settled, next, false);
        }
        Ok(())
    }

    fn send_deck_commit(&mut self, settled: VoxidConfig, next: VoxidConfig, resent: bool) {
        let Some(deck) = &mut self.deck_commit else {
            return;
        };
        let is_sent = deck.send(&self.endpoint, Job::Commit(Box::new(next.clone())));
        deck.settled = settled;
        deck.base = None;
        deck.resent = resent;
        deck.sent_any = true;
        deck.state = DeckCommitState::Sent {
            sent: next,
            // Without a thread nothing reached the daemon.
            outcome: (!is_sent).then(|| DeckCommitOutcome::Refused {
                message: "could not start the thread that loads audio files".to_string(),
            }),
        };
        self.poll.wait_for_deck_commit(is_sent);
    }

    /// Holds `stop` when the daemon cannot take it now. Returns `false` when it must be sent as
    /// usual.
    pub(super) fn hold_stop(&mut self, stop: HeldStop) -> Result<bool, EngineError> {
        if self.holds_stop(|held| held.has_same_target(&stop)) {
            return Ok(true);
        }
        if self.deck_commit.is_none() {
            return Ok(false);
        }
        self.ensure_daemon_attached()?;
        if let Some(deck) = &mut self.deck_commit {
            deck.stops.push(stop);
        }
        Ok(true)
    }

    /// Also looks at the stops set aside during a restart, which may fail and leave the daemon.
    fn holds_stop(&self, wanted: impl Fn(&HeldStop) -> bool) -> bool {
        let set_aside = self.set_aside.as_ref().map(|(deck, _)| deck);
        self.deck_commit
            .as_ref()
            .or(set_aside)
            .is_some_and(|deck| deck.holds(wanted))
    }

    pub fn is_recording_stop_held(&self) -> bool {
        self.holds_stop(HeldStop::is_recording)
    }

    pub(crate) fn is_bgm_stop_held(&self) -> bool {
        self.holds_stop(|stop| matches!(stop, HeldStop::Bgm { .. }))
    }

    pub(crate) fn is_foley_stop_held(&self, id: &str) -> bool {
        self.holds_stop(|stop| matches!(stop, HeldStop::Foley { track_id } if track_id == id))
    }

    pub(crate) fn is_se_clear_held(&self, id: &str) -> bool {
        self.holds_stop(|stop| matches!(stop, HeldStop::SeQueue { queue_id } if queue_id == id))
    }

    /// Forgets the held stops if the daemon that played and recorded is gone. The connection alone
    /// does not tell, because it can also be refused by a daemon that still runs.
    pub(super) fn drop_stops_of_ended_daemon(&mut self) {
        let set_aside = self.set_aside.as_mut().map(|(deck, _)| deck);
        let Some(deck) = self.deck_commit.as_mut().or(set_aside) else {
            return;
        };
        if !deck.has_stops() {
            return;
        }
        let pid = read_daemon_lock_pid(&self.runtime_dir);
        if !voxid::engine::is_runtime_lock_held(&self.runtime_dir) || deck.is_replaced_by(pid) {
            deck.drop_stops();
        }
    }

    /// Saves the configuration of the screen without asking the daemon, which reads the file when
    /// it starts. Sets the commit aside, in case the restart fails and the daemon goes on.
    pub(super) fn save_and_set_aside_deck_commit(&mut self) -> Result<(), EngineError> {
        let written_before = self.last_written_config();
        let cfg = self.config.normalized();
        self.save_config_and_record(&cfg)?;
        self.pending_save = false;
        self.last_dirty_at = None;
        if let Some(mut deck) = self.deck_commit.take() {
            deck.base
                .get_or_insert_with(|| written_before.unwrap_or_else(|| deck.settled.clone()));
            if matches!(deck.state, DeckCommitState::Reading { .. }) {
                // The restart drops the question.
                deck.state = DeckCommitState::Unknown {
                    sent: deck.sent().clone(),
                };
            }
            self.set_aside = self.loading_over.take().map(|before| (deck, before));
        }
        self.poll.wait_for_deck_commit(false);
        Ok(())
    }

    /// Goes on with the commit and the held stops after a restart that failed.
    pub(super) fn resume_deck_commit(&mut self) {
        let Some((deck, before)) = self.set_aside.take() else {
            return;
        };
        self.poll.wait_for_deck_commit(deck.is_in_flight());
        self.deck_commit = Some(deck);
        self.loading_over = Some(before);
    }

    /// Shuts down when the process ends without a request to quit. The daemon still gets the held
    /// stop of the recording, which it can carry out after this process has ended.
    pub fn shutdown_at_exit(&mut self) -> Result<(), EngineError> {
        self.drop_stops_of_ended_daemon();
        let is_stop_due = self.is_recording_stop_held();
        let result = self.shutdown();
        if is_stop_due {
            let request = IpcRequest::StopRecording;
            let _ = voxid::engine::post_ipc_request(&self.endpoint, &request, EXIT_STOP_WAIT);
        }
        result
    }

    pub(super) fn drop_deck_commit(&mut self) {
        self.deck_commit = None;
        self.set_aside = None;
        self.loading_over = None;
        self.poll.wait_for_deck_commit(false);
    }

    /// Follows a `Status` answer while a commit is pending.
    pub(super) fn follow_status_of_deck_commit(&mut self, status: &AudioEngineStatus) {
        let pid = read_daemon_lock_pid(&self.runtime_dir);
        let Some(deck) = &mut self.deck_commit else {
            return;
        };
        if deck.is_in_flight() {
            return;
        }
        if deck.is_replaced_by(pid) {
            deck.drop_stops();
        }
        deck.daemon_pid = pid.or(deck.daemon_pid);
        if let Some(stop) = deck.unconfirmed_stop.take() {
            let is_same_session = matches!(&stop, HeldStop::Recording { path }
                if path.is_none() || path == status.recording_session_path());
            if status.recording_active && is_same_session {
                deck.stops.push(stop);
            } else {
                self.stops_ended
                    .push(StopOutcome::RecordingStopped(Box::new(status.clone())));
            }
        }
        deck.send_stops(&self.endpoint);
        self.read_config_for_deck_commit();
    }

    /// Asks for the configuration of the daemon after a commit whose result is unknown.
    pub(super) fn read_config_for_deck_commit(&mut self) {
        let Some(deck) = &mut self.deck_commit else {
            return;
        };
        if deck.has_stops()
            || matches!(deck.state, DeckCommitState::Sent { .. })
            || self.poll.is_reattaching()
        {
            return;
        }
        deck.state = DeckCommitState::Reading {
            sent: deck.sent().clone(),
        };
        self.poll.expect_known_config();
        self.ask_for_daemon_config();
    }

    /// Takes the results of the thread, and lays the edits of the screen over what the daemon
    /// runs. While something is dragged, only the held stops go on.
    pub(crate) fn poll_deck_commit(&mut self, is_dragging: bool) -> DeckCommitNews {
        let mut news = DeckCommitNews::default();
        self.receive_deck_results();
        news.stops = std::mem::take(&mut self.stops_ended);
        let Some(deck) = &mut self.deck_commit else {
            return news;
        };
        if matches!(
            deck.state,
            DeckCommitState::Sent {
                outcome: Some(_),
                ..
            }
        ) {
            deck.send_stops(&self.endpoint);
        }
        // Showing a stop may edit the layout, which then goes out with the next commit.
        if is_dragging || deck.has_stops() || !news.stops.is_empty() {
            return news;
        }
        let outcome = match &mut deck.state {
            DeckCommitState::Sent { outcome, .. } => outcome.take(),
            DeckCommitState::Unknown { .. } => None,
            DeckCommitState::Reading { .. } => {
                self.take_in_read_config(&mut news);
                return news;
            }
        };
        let (sent, settled) = (deck.sent().clone(), deck.settled.clone());
        match outcome {
            Some(DeckCommitOutcome::Accepted { config, revision }) => {
                if let Some(revision) = revision {
                    self.config_revision = revision;
                }
                let ours = self.config.normalized();
                let (next, dropped) = lay_over(&sent, &ours, &config, &ours);
                self.announce_dropped_edits(&dropped);
                self.go_on_with(next, *config, false, &mut news);
            }
            Some(DeckCommitOutcome::Refused { message }) => {
                news.refused = Some(message);
                self.take_back(&sent, settled, &mut news);
            }
            Some(DeckCommitOutcome::Unknown) | None => {}
        }
        news
    }

    /// Returns after the daemon has taken every change of a deck, or the reason why it refused
    /// one. For tests that have no ticks and whose daemon answers.
    #[doc(hidden)]
    pub fn finish_deck_commit_for_test(&mut self) -> Result<(), EngineError> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut refused = None;
        while self.is_deck_commit_pending() {
            assert!(Instant::now() < deadline, "the deck commit never ends");
            refused = self.poll_deck_commit(false).refused.or(refused);
            std::thread::sleep(Duration::from_millis(2));
        }
        refused.map_or(Ok(()), |message| Err(EngineError::Ipc(message)))
    }

    fn receive_deck_results(&mut self) {
        loop {
            let Some(deck) = &mut self.deck_commit else {
                return;
            };
            let Some(worker) = &deck.worker else {
                return;
            };
            let result = match worker.results.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    deck.worker = None;
                    if !deck.is_in_flight() {
                        return;
                    }
                    JobResult::Commit(DeckCommitOutcome::Unknown)
                }
            };
            match result {
                JobResult::Commit(DeckCommitOutcome::Unknown) => {
                    deck.state = DeckCommitState::Unknown {
                        sent: deck.sent().clone(),
                    };
                    // Only an answer from now on tells that the daemon is back.
                    self.poll.forget(PollKind::Status);
                    self.poll.wait_for_deck_commit(false);
                }
                JobResult::Commit(answer) => {
                    if matches!(answer, DeckCommitOutcome::Accepted { .. }) {
                        self.poll.count_operation();
                    }
                    if let DeckCommitState::Sent { outcome, .. } = &mut deck.state {
                        *outcome = Some(answer);
                    }
                    self.poll.wait_for_deck_commit(false);
                    self.poll.note_answer_elsewhere();
                }
                JobResult::Stop(answer) => {
                    if !deck.sending_stops.is_empty() {
                        let stop = deck.sending_stops.remove(0);
                        self.finish_stop(stop, *answer);
                    }
                }
            }
        }
    }

    fn finish_stop(&mut self, stop: HeldStop, answer: Result<IpcResponse, EngineError>) {
        let outcome = match answer {
            Ok(IpcResponse::Error { message, .. }) => StopOutcome::Failed { stop, message },
            Ok(answer) => {
                self.poll.record_operation(&stop.request(), &answer);
                match answer {
                    IpcResponse::Status(status) => {
                        self.observe_recording_status(&status);
                        self.remember_status(status.clone());
                        StopOutcome::RecordingStopped(Box::new(status))
                    }
                    _ => StopOutcome::Stopped(stop),
                }
            }
            Err(_) if stop.is_recording() => {
                self.poll.forget(PollKind::Status);
                if let Some(deck) = &mut self.deck_commit {
                    deck.unconfirmed_stop = Some(stop);
                }
                return;
            }
            Err(err) => StopOutcome::Failed {
                stop,
                message: err.to_string(),
            },
        };
        self.stops_ended.push(outcome);
    }

    /// Handles a result that was unknown, once the configuration of the daemon has arrived.
    fn take_in_read_config(&mut self, news: &mut DeckCommitNews) {
        let Some(answers) = self.take_reattach_answers() else {
            return;
        };
        let base = self.last_written_config();
        let Some(deck) = &mut self.deck_commit else {
            return;
        };
        let sent = deck.sent().clone();
        let Some((read, status)) = answers else {
            deck.state = DeckCommitState::Unknown { sent };
            return;
        };
        let (resent, sent_any) = (deck.resent, deck.sent_any);
        let written = deck.base.as_ref().or(base.as_ref());
        let deck_base = written.unwrap_or(&deck.settled);
        let (expected, dropped) = lay_over(deck_base, &sent, &read, &read);
        self.announce_dropped_edits(&dropped);
        self.adopt_daemon(status);
        let is_applied = expected == read;
        if resent && !is_applied {
            news.refused = Some(NOT_APPLIED_MESSAGE.to_string());
            self.take_back(&sent, read, news);
            return;
        }
        let ours = self.config.normalized();
        let (next, dropped) = lay_over(&sent, &ours, &expected, &ours);
        self.announce_dropped_edits(&dropped);
        self.go_on_with(next, read, sent_any && !is_applied, news);
    }

    /// Undoes what was sent and keeps the edits made after it.
    fn take_back(&mut self, sent: &VoxidConfig, daemon: VoxidConfig, news: &mut DeckCommitNews) {
        let ours = self.config.normalized();
        let (next, _) = lay_over(sent, &ours, &daemon, &daemon);
        self.go_on_with(next, daemon, false, news);
    }

    /// Shows `next`. Sends it when it differs from what the daemon runs, and ends the wait
    /// otherwise.
    fn go_on_with(
        &mut self,
        next: VoxidConfig,
        daemon: VoxidConfig,
        resent: bool,
        news: &mut DeckCommitNews,
    ) {
        news.config_changed |= self.config.normalized() != next;
        self.config = next.clone();
        if next != daemon {
            self.mark_dirty();
            self.send_deck_commit(daemon, next, resent);
            return;
        }
        self.deck_commit = None;
        self.poll.forget(PollKind::IoDiagnostics);
        self.ask_daemon(PollKind::IoDiagnostics, IpcRequest::IoDiagnostics);
        if self.last_written_config().as_ref() == Some(&self.config) {
            self.pending_save = false;
            self.last_dirty_at = None;
            return;
        }
        self.mark_dirty();
        // The daemon has it, and a busy lock is tried again on the next tick (root ADR 0247).
        self.sent_before_busy = Some(self.config.clone());
        self.last_dirty_at = Instant::now().checked_sub(SAVE_DEBOUNCE);
        news.save_error = self.flush_debounced_save().err().map(|err| err.to_string());
    }
}
