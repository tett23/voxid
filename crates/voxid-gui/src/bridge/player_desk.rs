//! The player as the screen uses it: changes of the items of the decks, playback, and what the
//! player says about itself (root ADR 0262). Nothing here waits for the player, except in the end.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use super::player_link::has_queue_input;
use voxid::config::{InputSourceKind, VoxidConfig};
use voxid::engine::{EngineError, IpcRequest, IpcResponse, SeQueueStatusEntry};
use voxid::player::client::{PlayerClient, Replacement};
use voxid::player::config::{DeckSet, PlayerConfig};
use voxid::player::diff::{asset_edits, deck_edits};
use voxid::player::edit::{EditDeck, ItemOp, PlayerEdit, ProfileOp};
use voxid::player::request::PlayerStatus;

/// Longest wait of the thread for one answer to a change or to a playback request.
const ANSWER_WAIT: Duration = Duration::from_secs(40);
/// The same for a question that is asked again anyway.
const QUESTION_WAIT: Duration = Duration::from_secs(5);
const STATUS_INTERVAL: Duration = Duration::from_secs(1);
/// The same while files are read, whose end the screen shows.
const LOADING_INTERVAL: Duration = Duration::from_millis(200);
/// How long an answer may take before the screen calls the player silent.
const SILENT_AFTER: Duration = Duration::from_secs(3);
/// How often another build of the player is looked at that could not be replaced while it played.
const REPLACE_INTERVAL: Duration = Duration::from_secs(30);
/// After how many attempts without an answer a change is given up.
const MAX_UNANSWERED: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayerState {
    /// None has run since the GUI started. The first change or playback starts one.
    NotStarted,
    Starting,
    Running,
    /// It ran and does not run any more.
    Stopped,
    NotResponding,
}

/// An edit and the configuration profile that it changes.
#[derive(Debug, Clone, PartialEq)]
struct Change {
    profile: Option<String>,
    edit: PlayerEdit,
}

impl Change {
    fn of(profile: Option<&str>) -> impl Fn(PlayerEdit) -> Self {
        let profile = profile.map(str::to_string);
        move |edit| Self {
            profile: profile.clone(),
            edit,
        }
    }

    /// Returns `config` with this change, or without it when it no longer fits.
    fn on(&self, config: PlayerConfig) -> PlayerConfig {
        let changed = self.edit.apply(&config, self.profile.as_deref());
        changed.unwrap_or(config)
    }
}

/// Everything that differs in the profiles that both have, in the order in which it is sent.
fn changes(from: &PlayerConfig, to: &PlayerConfig) -> Vec<Change> {
    let mut changes = Vec::new();
    let assets = asset_edits(&from.assets, &to.assets);
    changes.extend(assets.into_iter().map(Change::of(None)));
    let known = from
        .profiles
        .iter()
        .map(|profile| Some(profile.id.as_str()));
    for id in std::iter::once(None).chain(known) {
        if let (Some(from), Some(to)) = (from.decks_of(id), to.decks_of(id)) {
            let (first, last) = deck_edits(from, to);
            changes.extend(first.into_iter().chain(last).map(Change::of(id)));
        }
    }
    changes
}

/// Takes out the track or queue that `edit` adds.
fn removal_of_added(edit: &PlayerEdit) -> Option<PlayerEdit> {
    match edit {
        PlayerEdit::Track {
            deck,
            id,
            op: ItemOp::Add(_),
        } => Some(PlayerEdit::Track {
            deck: *deck,
            id: id.clone(),
            op: ItemOp::Remove,
        }),
        PlayerEdit::SeQueue {
            id,
            op: ItemOp::Add(_),
        } => Some(PlayerEdit::SeQueue {
            id: id.clone(),
            op: ItemOp::Remove,
        }),
        _ => None,
    }
}

/// Lays the difference between `base` and `ours` over `theirs`.
fn lay_over(base: &PlayerConfig, ours: &PlayerConfig, theirs: &PlayerConfig) -> PlayerConfig {
    let edits = changes(base, ours);
    let laid = edits
        .iter()
        .fold(theirs.clone(), |config, change| change.on(config));
    laid.normalized()
}

/// Changes of the items that `from` and `to` stand for, laid over the items of `config`.
pub(crate) fn follow_items(
    config: voxid::config::VoxidConfig,
    from: &PlayerConfig,
    to: &PlayerConfig,
) -> voxid::config::VoxidConfig {
    let id = config.active_config_profile.clone();
    let (Some(from_decks), Some(to_decks)) =
        (from.decks_of(id.as_deref()), to.decks_of(id.as_deref()))
    else {
        return config;
    };
    let of = |decks: DeckSet, assets| PlayerConfig {
        decks,
        assets,
        ..PlayerConfig::default()
    };
    let next = lay_over(
        &of(from_decks.clone(), from.assets.clone()),
        &of(to_decks.clone(), to.assets.clone()),
        &of(DeckSet::from_config(&config), config.assets.clone()),
    );
    let without_profile = voxid::config::VoxidConfig {
        active_config_profile: None,
        ..config
    };
    voxid::config::VoxidConfig {
        active_config_profile: id,
        ..voxid::player::diff::with_items(&without_profile, &next)
    }
}

enum Job {
    Change(Change),
    /// Reads `player.toml` anew.
    GetConfig,
    Status,
    Playback,
    Queues,
    Play(IpcRequest),
    Start,
    Replace,
}

enum JobResult {
    Change(Result<PlayerConfig, EngineError>),
    Config(Result<PlayerConfig, EngineError>),
    Status(Result<PlayerStatus, EngineError>),
    Playback(Result<IpcResponse, EngineError>),
    Queues(Result<IpcResponse, EngineError>),
    Play(Result<IpcResponse, EngineError>),
    Started(Result<(), EngineError>),
    Replaced(Result<Replacement, EngineError>),
}

/// Sends one thing after the other. Ends after the answer that it waits for when it is dropped.
struct Worker {
    jobs: Sender<Job>,
    results: Receiver<JobResult>,
}

impl Worker {
    fn spawn(client: PlayerClient) -> std::io::Result<Self> {
        let (jobs, job_rx) = channel::<Job>();
        let (result_tx, results) = channel();
        std::thread::Builder::new()
            .name("voxid-player-client".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    if result_tx.send(carry_out(&client, job)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { jobs, results })
    }
}

fn carry_out(client: &PlayerClient, job: Job) -> JobResult {
    match job {
        Job::Change(change) => JobResult::Change(
            client
                .check_config_path(ANSWER_WAIT)
                .and_then(|()| client.edit(change.profile.as_deref(), &change.edit, ANSWER_WAIT)),
        ),
        Job::GetConfig => JobResult::Config(client.config(QUESTION_WAIT)),
        Job::Status => JobResult::Status(client.status(QUESTION_WAIT)),
        Job::Playback => {
            JobResult::Playback(client.ask(&IpcRequest::PlaybackStatus, QUESTION_WAIT))
        }
        Job::Queues => {
            let request = IpcRequest::SeQueueStatus { queue_id: None };
            JobResult::Queues(client.ask(&request, QUESTION_WAIT))
        }
        Job::Play(request) => JobResult::Play(client.carry_out(&request, ANSWER_WAIT)),
        Job::Start => JobResult::Started(client.start()),
        Job::Replace => JobResult::Replaced(client.replace_outdated(QUESTION_WAIT)),
    }
}

/// What has happened since the last look, for the screen to follow.
#[derive(Debug, Default)]
pub(crate) struct PlayerNews {
    /// The items, the state, or the faults differ.
    pub(crate) changed: bool,
    /// Another program has changed the items from the first to the second.
    pub(crate) others: Vec<(PlayerConfig, PlayerConfig)>,
    /// Why the player did not take a change. All that it did not have is undone.
    pub(crate) refused: Option<String>,
    /// Why something does not play.
    pub(crate) not_played: Option<String>,
    pub(crate) notice: Option<String>,
}

impl PlayerNews {
    pub(crate) fn is_empty(&self) -> bool {
        !self.changed
            && self.others.is_empty()
            && self.refused.is_none()
            && self.not_played.is_none()
            && self.notice.is_none()
    }
}

pub(in crate::bridge) struct PlayerDesk {
    client: PlayerClient,
    worker: Option<Worker>,
    /// What the player said last.
    known: PlayerConfig,
    /// What the screen shows. The difference is sent, one edit after the other.
    wanted: PlayerConfig,
    /// Changes of whole profiles, which `wanted` already has.
    profile_ops: VecDeque<Change>,
    /// Those that the player did not take, although the files of the profiles have changed. They
    /// are sent before the next change, or when the player is back.
    put_off: VecDeque<Change>,
    /// The change that has no answer yet.
    sent: Option<Change>,
    /// Take out the tracks and queues whose inputs the daemon may not have taken yet.
    removals_of_added: Vec<PlayerEdit>,
    /// `known` may be old, so nothing is sent before it has been read.
    is_known_old: bool,
    is_config_asked: bool,
    state: PlayerState,
    status: Option<PlayerStatus>,
    status_asked_at: Option<Instant>,
    next_status_at: Instant,
    /// Statuses that have arrived.
    status_count: u64,
    /// How many changes in a row have had no answer.
    unanswered: u8,
    /// The count at which the status is from after the last change.
    status_wanted: u64,
    is_playback_asked: bool,
    /// The answer on its way is from before the last operation.
    is_playback_old: bool,
    playback: Option<Result<IpcResponse, EngineError>>,
    are_queues_asked: bool,
    are_queues_old: bool,
    queues: Option<Vec<SeQueueStatusEntry>>,
    /// The next look at a player of another build. `None` while it is being replaced.
    next_replace_at: Option<Instant>,
    has_told_of_other_build: bool,
    /// Build of the player that was asked to end last.
    ended_build: Option<String>,
    /// The build that came back after that, which its service starts. It is not replaced again.
    kept_build: Option<String>,
    has_told_of_service: bool,
    news: PlayerNews,
}

impl PlayerDesk {
    pub(in crate::bridge) fn new(client: PlayerClient, known: PlayerConfig) -> Self {
        let now = Instant::now();
        Self {
            client,
            worker: None,
            wanted: known.clone(),
            known,
            profile_ops: VecDeque::new(),
            put_off: VecDeque::new(),
            sent: None,
            removals_of_added: Vec::new(),
            is_known_old: false,
            is_config_asked: false,
            state: PlayerState::NotStarted,
            status: None,
            status_asked_at: None,
            next_status_at: now,
            status_count: 0,
            unanswered: 0,
            status_wanted: 0,
            is_playback_asked: false,
            is_playback_old: false,
            playback: None,
            are_queues_asked: false,
            are_queues_old: false,
            queues: None,
            next_replace_at: Some(now),
            has_told_of_other_build: false,
            ended_build: None,
            kept_build: None,
            has_told_of_service: false,
            news: PlayerNews::default(),
        }
    }

    /// The items with every change of the screen.
    pub(in crate::bridge) const fn items(&self) -> &PlayerConfig {
        &self.wanted
    }

    pub(in crate::bridge) fn state(&self) -> PlayerState {
        let is_silent = self
            .status_asked_at
            .is_some_and(|asked| asked.elapsed() >= SILENT_AFTER);
        if is_silent && self.state == PlayerState::Running {
            return PlayerState::NotResponding;
        }
        self.state
    }

    pub(in crate::bridge) const fn status(&self) -> Option<&PlayerStatus> {
        match self.state {
            PlayerState::Running | PlayerState::NotResponding => self.status.as_ref(),
            _ => None,
        }
    }

    fn send(&mut self, job: Job) -> bool {
        if self.worker.is_none() {
            self.worker = Worker::spawn(self.client.clone()).ok();
        }
        let sent = self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.jobs.send(job).is_ok());
        if !sent {
            self.worker = None;
        }
        sent
    }

    /// Has the items of `profile` changed by `edits`, which come from the difference to
    /// [`Self::items`].
    pub(in crate::bridge) fn change<'a>(
        &mut self,
        profile: Option<&str>,
        edits: impl IntoIterator<Item = &'a PlayerEdit>,
    ) {
        self.resume_profile_ops();
        for edit in edits {
            self.removals_of_added.extend(removal_of_added(edit));
            let change = Change::of(profile)(edit.clone());
            self.wanted = change.on(std::mem::take(&mut self.wanted));
        }
    }

    /// Has a whole profile changed, after its file has been.
    pub(in crate::bridge) fn change_profile(&mut self, active: Option<&str>, edit: PlayerEdit) {
        self.resume_profile_ops();
        let change = Change::of(active)(edit);
        self.wanted = change.on(std::mem::take(&mut self.wanted));
        self.profile_ops.push_back(change);
    }

    fn resume_profile_ops(&mut self) {
        for change in std::mem::take(&mut self.put_off) {
            self.wanted = change.on(std::mem::take(&mut self.wanted));
            self.profile_ops.push_back(change);
        }
    }

    /// Makes a profile with `decks`, or gives them to the one that there is.
    pub(in crate::bridge) fn set_profile(&mut self, id: &str, decks: DeckSet) {
        if self.wanted.decks_of(Some(id)).is_none() {
            let id = id.to_string();
            let op = ProfileOp::Save;
            self.change_profile(None, PlayerEdit::Profile { id, op });
        }
        let mut profiles = self.wanted.profiles.iter_mut();
        if let Some(profile) = profiles.find(|profile| profile.id == id) {
            profile.decks = decks;
        }
    }

    /// Goes back to `items`, which [`Self::items`] gave before a change that failed elsewhere.
    pub(in crate::bridge) fn go_back_to(&mut self, items: PlayerConfig) {
        self.wanted = items;
        self.removals_of_added.clear();
    }

    /// Plays or stops something without waiting. A failure comes with the news.
    pub(in crate::bridge) fn play(&mut self, request: IpcRequest) -> Result<(), EngineError> {
        if self.state != PlayerState::Running && self.client.can_start() {
            self.state = PlayerState::Starting;
        }
        if self.send(Job::Play(request)) {
            // Answers on their way are from before.
            self.is_playback_old = self.is_playback_asked;
            self.are_queues_old = self.are_queues_asked;
            Ok(())
        } else {
            Err(EngineError::Ipc(
                "could not start the thread that talks to the player".to_string(),
            ))
        }
    }

    pub(in crate::bridge) fn start(&mut self) {
        self.state = PlayerState::Starting;
        self.send(Job::Start);
    }

    /// Whether the player lacks an item of the screen or still reads its file.
    pub(in crate::bridge) fn is_loading(&self, path: &str) -> bool {
        let is_read = |status: &PlayerStatus| status.loading.iter().any(|known| known == path);
        self.status().is_some_and(is_read) || (self.has_changes() && !self.has_path(path))
    }

    fn has_path(&self, path: &str) -> bool {
        let sets = std::iter::once(&self.known.decks)
            .chain(self.known.profiles.iter().map(|profile| &profile.decks));
        sets.into_iter().any(|decks| {
            let tracks = decks.bgm_deck.tracks.iter();
            tracks
                .chain(&decks.foley_loops.tracks)
                .any(|track| track.path == path)
                || decks.se_buttons.iter().any(|pad| pad.asset_path == path)
        })
    }

    /// Reads the file of the player anew, which another program has changed.
    pub(in crate::bridge) const fn read_again(&mut self) {
        self.is_known_old = true;
    }

    /// Whether the player does not have everything that the screen shows.
    pub(in crate::bridge) fn has_changes(&self) -> bool {
        self.sent.is_some() || !self.profile_ops.is_empty() || self.known != self.wanted
    }

    /// Whether the daemon must wait, because the input of a queue comes after the queue.
    pub(in crate::bridge) fn adds_queue(&self) -> bool {
        let sets = |config: &PlayerConfig| {
            let profiles = config.profiles.iter();
            let profiles =
                profiles.map(|profile| (Some(profile.id.clone()), profile.decks.clone()));
            std::iter::once((None, config.decks.clone()))
                .chain(profiles)
                .collect::<Vec<_>>()
        };
        sets(&self.wanted).into_iter().any(|(id, wanted)| {
            self.known.decks_of(id.as_deref()).is_some_and(|known| {
                let known = &known.se_queues;
                let mut queues = wanted.se_queues.iter();
                queues.any(|queue| known.iter().all(|other| other.id != queue.id))
            })
        })
    }

    /// The daemon has taken the inputs of all items.
    pub(in crate::bridge) fn keep_added_items(&mut self) {
        self.removals_of_added.clear();
    }

    /// Undoes what depends on inputs that the daemon has refused to add or remove, after which it
    /// has those of `config`.
    pub(in crate::bridge) fn follow_refusal(
        &mut self,
        profile: Option<&str>,
        config: &VoxidConfig,
    ) {
        let has_input = |id: &str| has_queue_input(config, id);
        let mut edits = std::mem::take(&mut self.removals_of_added);
        edits.retain(|edit| match edit {
            PlayerEdit::Track { deck, .. } => {
                let kind = match deck {
                    EditDeck::Bgm => InputSourceKind::BgmDeck,
                    EditDeck::Foley => InputSourceKind::FoleyLoops,
                };
                config.inputs.iter().all(|input| input.source_kind != kind)
            }
            PlayerEdit::SeQueue { id, .. } => !has_input(id),
            _ => false,
        });
        if let (Some(known), Some(wanted)) =
            (self.known.decks_of(profile), self.wanted.decks_of(profile))
        {
            for queue in &known.se_queues {
                let is_gone = wanted.se_queues.iter().all(|other| other.id != queue.id);
                if !is_gone || !has_input(&queue.id) {
                    continue;
                }
                edits.push(PlayerEdit::SeQueue {
                    id: queue.id.clone(),
                    op: ItemOp::Add(queue.clone()),
                });
                let pads = known.se_buttons.iter();
                edits.extend(pads.filter(|pad| pad.queue_id == queue.id).map(|pad| {
                    PlayerEdit::SeButton {
                        id: pad.id.clone(),
                        op: ItemOp::Add(pad.clone()),
                    }
                }));
            }
        }
        self.change(profile, &edits);
        self.removals_of_added.clear();
    }

    /// Takes answers, and sends what is due. `has_input` tells for which queues the daemon has an
    /// input, or may have one. Those are not removed yet.
    pub(in crate::bridge) fn poll(&mut self, has_input: impl Fn(&str) -> bool) -> PlayerNews {
        self.receive();
        self.send_next_change(has_input);
        let now = Instant::now();
        if self.status_asked_at.is_none() && now >= self.next_status_at && self.send(Job::Status) {
            self.status_asked_at = Some(now);
        }
        std::mem::take(&mut self.news)
    }

    /// Queue of the pad `id`, when the screen has removed that queue too.
    fn queue_removed_with_pad(&self, profile: Option<&str>, id: &str) -> Option<&str> {
        let known = self.known.decks_of(profile)?;
        let wanted = self.wanted.decks_of(profile)?;
        let pad = known.se_buttons.iter().find(|pad| pad.id == id)?;
        let is_kept = wanted
            .se_queues
            .iter()
            .any(|queue| queue.id == pad.queue_id);
        (!is_kept).then_some(pad.queue_id.as_str())
    }

    fn send_next_change(&mut self, has_input: impl Fn(&str) -> bool) {
        if self.sent.is_some() || self.is_config_asked {
            return;
        }
        if self.is_known_old {
            // Only an answer tells that the player is back.
            if self.state == PlayerState::Running {
                self.is_config_asked = self.send(Job::GetConfig);
            }
            return;
        }
        let must_wait = |change: &Change| match &change.edit {
            PlayerEdit::SeQueue {
                id,
                op: ItemOp::Remove,
            } => has_input(id),
            // The pads of a queue go with it, and stay when it does.
            PlayerEdit::SeButton {
                id,
                op: ItemOp::Remove,
            } => self
                .queue_removed_with_pad(change.profile.as_deref(), id)
                .is_some_and(&has_input),
            _ => false,
        };
        let left = changes(&self.known, &self.wanted);
        let is_told = !left.is_empty() || !self.profile_ops.is_empty();
        let next = left
            .into_iter()
            .find(|change| !must_wait(change))
            .or_else(|| self.profile_ops.front().cloned());
        let Some(change) = next else {
            if !is_told && self.known != self.wanted {
                // No change can tell the rest, such as the order after going back.
                self.wanted.clone_from(&self.known);
                self.news.changed = true;
            }
            return;
        };
        if self.send(Job::Change(change.clone())) {
            self.sent = Some(change);
        } else {
            self.refuse_all("could not start the thread that talks to the player".to_string());
        }
    }

    fn receive(&mut self) {
        while let Some(worker) = &self.worker {
            match worker.results.try_recv() {
                Ok(result) => self.take_in(result),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    // The thread panicked.
                    self.worker = None;
                    self.is_known_old |= self.sent.take().is_some();
                    self.status_asked_at = None;
                    self.is_config_asked = false;
                    self.is_playback_asked = false;
                    self.is_playback_old = false;
                    self.are_queues_asked = false;
                    self.are_queues_old = false;
                }
            }
        }
    }

    fn take_in(&mut self, result: JobResult) {
        match result {
            JobResult::Change(answer) => self.take_in_change(answer),
            JobResult::Config(answer) => {
                self.is_config_asked = false;
                if let Ok(config) = answer {
                    self.is_known_old = false;
                    let base = self.known.clone();
                    self.adopt(config, base);
                }
            }
            JobResult::Status(answer) => self.take_in_status(answer),
            JobResult::Playback(answer) => {
                self.is_playback_asked = false;
                if !std::mem::take(&mut self.is_playback_old) {
                    self.playback = Some(answer);
                }
            }
            JobResult::Queues(answer) => {
                self.are_queues_asked = false;
                if !std::mem::take(&mut self.are_queues_old) {
                    self.queues = Some(match answer {
                        Ok(IpcResponse::SeQueueStatus(entries)) => entries,
                        _ => Vec::new(),
                    });
                }
            }
            JobResult::Play(answer) => {
                self.next_status_at = Instant::now();
                self.news.not_played = match answer {
                    Ok(IpcResponse::Error { message, .. }) => Some(message),
                    Ok(_) => return,
                    Err(err) => Some(self.explain(err)),
                };
            }
            JobResult::Started(answer) => {
                self.next_status_at = Instant::now();
                if let Err(err) = answer {
                    self.state = PlayerState::Stopped;
                    self.news.changed = true;
                    self.news.not_played = Some(self.explain(err));
                }
            }
            JobResult::Replaced(answer) => {
                self.next_status_at = Instant::now();
                self.next_replace_at = Some(Instant::now() + REPLACE_INTERVAL);
                if matches!(answer, Ok(Replacement::Replaced)) {
                    self.kept_build = self.ended_build.take();
                }
                let is_playing = matches!(answer, Ok(Replacement::Playing));
                if is_playing && !std::mem::replace(&mut self.has_told_of_other_build, true) {
                    self.news.notice = Some(
                        "The audio player is of another version. It is replaced once nothing plays, \
                         or when you run `voxid player stop`."
                            .to_string(),
                    );
                }
            }
        }
    }

    fn explain(&mut self, error: EngineError) -> String {
        match error {
            EngineError::NotRunning => {
                self.stopped();
                "The audio player is not running.".to_string()
            }
            EngineError::Ipc(message) | EngineError::InvalidConfig(message) => message,
            other => other.to_string(),
        }
    }

    fn take_in_change(&mut self, answer: Result<PlayerConfig, EngineError>) {
        let Some(change) = self.sent.take() else {
            return;
        };
        self.next_status_at = Instant::now();
        match answer {
            Ok(config) => {
                self.unanswered = 0;
                if self.profile_ops.front() == Some(&change) {
                    self.profile_ops.pop_front();
                }
                let expected = change.on(self.known.clone());
                self.adopt(config, expected);
                self.status_wanted = self.status_after_now();
            }
            Err(EngineError::InvalidConfig(message)) => self.refuse(&change, message),
            // The player may have it. It is asked once it answers again.
            Err(EngineError::Ipc(message)) if self.client.is_running() => {
                self.is_known_old = true;
                self.state = PlayerState::NotResponding;
                self.unanswered += 1;
                if self.unanswered == MAX_UNANSWERED {
                    self.unanswered = 0;
                    self.refuse(&change, message);
                }
            }
            Err(error) => {
                let message = self.explain(error);
                self.refuse_all(message);
            }
        }
    }

    /// Undoes `change` and keeps what was changed later, as far as it goes without it.
    fn refuse(&mut self, change: &Change, message: String) {
        if self.profile_ops.front() == Some(change) {
            // What follows may build on it.
            self.refuse_all(message);
            return;
        }
        let with_change = change.on(self.known.clone());
        self.wanted = lay_over(&with_change, &self.wanted, &self.known);
        if let Some(removal) = removal_of_added(&change.edit) {
            self.removals_of_added.retain(|other| *other != removal);
        }
        self.news.refused = Some(message);
        self.news.changed = true;
    }

    /// Nobody takes changes, so the screen goes back to what the player had.
    fn refuse_all(&mut self, message: String) {
        self.wanted.clone_from(&self.known);
        // The files of the profiles have changed already. To save one anew is up to the user, since
        // the items may be others by then.
        let mut config = self.known.clone();
        for change in std::mem::take(&mut self.profile_ops) {
            let saves = matches!(
                change.edit,
                PlayerEdit::Profile {
                    op: ProfileOp::Save,
                    ..
                }
            );
            if saves {
                continue;
            }
            if let Ok(next) = change.edit.apply(&config, change.profile.as_deref()) {
                config = next;
                self.put_off.push_back(change);
            }
        }
        self.removals_of_added.clear();
        self.news.refused = Some(message);
        self.news.changed = true;
    }

    /// Takes over what the player has. A difference to `expected` is of another program, and the
    /// changes of the screen go on top of it.
    fn adopt(&mut self, config: PlayerConfig, expected: PlayerConfig) {
        if config != expected {
            // Whole profiles come and go on both sides before the rest is compared.
            let with_profiles = |config: &PlayerConfig| {
                let ops = self.profile_ops.iter();
                ops.fold(config.clone(), |config, op| op.on(config))
            };
            self.wanted = lay_over(
                &with_profiles(&expected),
                &self.wanted,
                &with_profiles(&config),
            );
            self.news.others.push((expected, config.clone()));
            self.news.changed = true;
        }
        self.known = config;
    }

    fn take_in_status(&mut self, answer: Result<PlayerStatus, EngineError>) {
        self.status_asked_at = None;
        self.status_count += 1;
        let now = Instant::now();
        self.next_status_at = now + STATUS_INTERVAL;
        let was = (self.state, self.status.clone());
        match answer {
            Ok(status) => {
                if !status.loading.is_empty() {
                    self.next_status_at = now + LOADING_INTERVAL;
                }
                let source = |status: &PlayerStatus| (status.pid, status.config_revision);
                if self.status.as_ref().map(source) != Some(source(&status)) {
                    self.is_known_old = true;
                }
                self.state = PlayerState::Running;
                if was.0 != PlayerState::Running {
                    self.resume_profile_ops();
                }
                self.look_at_build(&status);
                self.status = Some(status);
            }
            Err(EngineError::NotRunning) if !self.client.is_running() => self.stopped(),
            Err(_) => self.state = PlayerState::NotResponding,
        }
        let shown = |status: &Option<PlayerStatus>| {
            let parts = |status: &PlayerStatus| {
                let link = status.link.clone();
                (link, status.loading.clone(), status.faults.clone())
            };
            status.as_ref().map(parts)
        };
        self.news.changed |= was.0 != self.state || shown(&was.1) != shown(&self.status);
    }

    /// Replaces a player of another build, unless its service has just brought that build back.
    fn look_at_build(&mut self, status: &PlayerStatus) {
        if !self.client.is_outdated(status) {
            return;
        }
        if status.build == self.kept_build {
            if !std::mem::replace(&mut self.has_told_of_service, true) {
                self.news.notice = Some(
                    "The service of the audio player starts another version. Run \
                     `voxid player install` to have it start this one."
                        .to_string(),
                );
            }
        } else if self
            .next_replace_at
            .is_some_and(|due| Instant::now() >= due)
            && self.send(Job::Replace)
        {
            self.next_replace_at = None;
            self.ended_build.clone_from(&status.build);
        }
    }

    fn stopped(&mut self) {
        self.status = None;
        if !matches!(self.state, PlayerState::NotStarted | PlayerState::Starting) {
            self.state = PlayerState::Stopped;
        }
    }

    /// Asks when `due`, and returns the answer when it has arrived.
    pub(in crate::bridge) fn poll_playback(
        &mut self,
        due: bool,
    ) -> Option<Result<IpcResponse, EngineError>> {
        self.receive();
        if due && !self.is_playback_asked {
            self.is_playback_asked = self.send(Job::Playback);
        }
        self.playback.take()
    }

    pub(in crate::bridge) fn poll_queues(&mut self, due: bool) -> Option<Vec<SeQueueStatusEntry>> {
        self.receive();
        if due && !self.are_queues_asked {
            self.are_queues_asked = self.send(Job::Queues);
        }
        self.queues.take()
    }

    /// Sends what is left, and returns whether the player got everything within `wait`.
    pub(in crate::bridge) fn finish(&mut self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        while self.has_changes() {
            let news = self.poll(|_| false);
            if news.refused.is_some() || Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }

    /// Whether a question has no answer yet.
    pub(in crate::bridge) const fn is_waiting(&self) -> bool {
        self.status_asked_at.is_some()
            || self.is_config_asked
            || self.is_playback_asked
            || self.are_queues_asked
    }

    /// Asks for the status anew, and returns how many statuses have arrived when that answer has.
    pub(in crate::bridge) fn ask_status_again(&mut self) -> u64 {
        self.next_status_at = Instant::now();
        self.status_after_now()
    }

    /// How many statuses have arrived when one asked from now on has.
    fn status_after_now(&self) -> u64 {
        // An answer on its way may be from before.
        self.status_count + 1 + u64::from(self.status_asked_at.is_some())
    }

    /// Whether the files that the last change brought may still be read, or be at fault.
    pub(in crate::bridge) fn awaits_status(&self) -> bool {
        let is_read = |status: &PlayerStatus| status.loading.is_empty();
        self.status_count < self.status_wanted || !self.status().is_none_or(is_read)
    }

    /// Whether `count` statuses have arrived, and the items of the player are known.
    pub(in crate::bridge) const fn has_settled(&self, count: u64) -> bool {
        self.status_count >= count && !self.is_known_old && !self.is_config_asked
    }

    /// The client, for questions that may wait for the answer.
    pub(in crate::bridge) const fn client(&self) -> &PlayerClient {
        &self.client
    }
}

#[cfg(test)]
mod tests;
