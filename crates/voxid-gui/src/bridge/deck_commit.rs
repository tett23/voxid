//! Changes that the attached daemon answers only after it has decoded audio files, or has opened or
//! closed audio devices, sent on a thread of their own
//! (docs/adr/0263-send-audio-file-changes-off-ui-thread.md,
//! docs/adr/0278-apply-device-changes-off-ui-thread.md).
//!
//! While one [`BackgroundCommit`] exists, the configuration of the bridge is that of the screen and
//! may be ahead of the daemon. Setting changes stay in it, stops are held, and every other request
//! is refused. [`GuiEngineBridge::poll_background_commit`] lays the edits over what the daemon
//! returns, and sends them in the order of [`next_step`].

use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use voxid::config::{InputDevice, OutputDevice};
use voxid::config_merge::merge_unsaved;
use voxid::engine::{EngineReconciler, FaultedSourceKind, LiveCommitPayload, ReconcilePlan};

use super::commit_steps::{self, Silence, Step, next_step, silences};
use super::daemon_poll::PollKind;
use super::*;
use crate::state_actions::deck_item_path;

mod recovery;

use recovery::RecoveryWait;

/// How long the daemon may take for one commit. It is shown as not responding only after this time.
pub(super) const ANSWER_WAIT_MS: u64 = 60_000;

/// Longest time that the end of the process takes to silence what should be silent, and to stop a
/// recording.
const EXIT_SEND_WAIT: Duration = Duration::from_secs(1);

/// How often a mute, a device that is turned off, or a commit that met the change of another
/// client is sent again.
const MAX_RESENDS: u8 = 3;

const LOADING_MESSAGE: &str = "Audio files are still loading. Try again in a moment.";
const APPLYING_MESSAGE: &str = "Audio devices are still being changed. Try again in a moment.";
const NOT_APPLIED_MESSAGE: &str =
    "The audio service stopped twice before it applied the change, so the change was undone.";
const CONFLICT_MESSAGE: &str =
    "The configuration kept being changed by another program, so the change was undone.";

/// What the daemon does before it answers. Selects the wording.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct BackgroundReasons {
    audio_files: bool,
    devices: bool,
}

impl BackgroundReasons {
    fn of(current: &VoxidConfig, next: &VoxidConfig, plan: &ReconcilePlan) -> Self {
        let audio_files = is_deck_change(current, next);
        // The inputs of the decks open no device of their own.
        let devices = plan.opens_or_closes_devices()
            && (!audio_files || has_other_device_change(current, next));
        Self {
            audio_files,
            devices,
        }
    }

    const fn is_none(self) -> bool {
        !self.audio_files && !self.devices
    }

    const fn join(self, other: Self) -> Self {
        Self {
            audio_files: self.audio_files || other.audio_files,
            devices: self.devices || other.devices,
        }
    }
}

/// A change of a device that is not in the sound yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingDeviceChange {
    Applying,
    TurningOff,
    MutePending,
    /// The daemon did not take it. It is sent again before the next change.
    NotApplied,
}

impl PendingDeviceChange {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Applying => "Applying...",
            Self::TurningOff => "Turning off...",
            Self::MutePending => "Mute pending",
            Self::NotApplied => "Not applied",
        }
    }
}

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

/// What [`GuiEngineBridge::poll_background_commit`] found, for the screen to follow.
#[derive(Debug, Default)]
pub(crate) struct BackgroundCommitNews {
    pub(crate) config_changed: bool,
    /// Why the daemon does not run what was sent. The undo history no longer fits then.
    pub(crate) refused: Option<String>,
    /// The daemon has everything, but `config.toml` could not be written.
    pub(crate) save_error: Option<String>,
    pub(crate) stops: Vec<StopOutcome>,
}

impl BackgroundCommitNews {
    pub(crate) const fn is_empty(&self) -> bool {
        !self.config_changed
            && self.refused.is_none()
            && self.save_error.is_none()
            && self.stops.is_empty()
    }
}

#[derive(Debug)]
enum CommitOutcome {
    Accepted {
        config: Box<VoxidConfig>,
        revision: Option<u64>,
    },
    /// The daemon is another one or has another configuration than expected, and has not got the
    /// commit.
    Conflict,
    Refused {
        /// Of the error of the daemon.
        code: Option<String>,
        message: String,
    },
    /// The daemon may or may not have carried it out.
    Unknown,
}

#[derive(Debug)]
enum CommitState {
    /// `outcome` waits for the held stops and the end of a drag.
    Sent {
        sent: VoxidConfig,
        outcome: Option<CommitOutcome>,
    },
    /// The result is unknown, and no question has been answered since.
    Unknown { sent: VoxidConfig },
    /// The configuration of the daemon has been asked for.
    Reading { sent: VoxidConfig },
    /// The rest waits for the end of a recovery. `sent` is what the daemon has, and `screen` the
    /// configuration of the GUI at the last look.
    Waiting {
        sent: VoxidConfig,
        screen: Box<VoxidConfig>,
    },
}

pub(super) struct BackgroundCommit {
    /// What the daemon accepted last.
    settled: VoxidConfig,
    /// Whether the daemon has all of `settled`. The GUI may have edits that no live request
    /// carries, such as those of the layout.
    is_exact: bool,
    /// Process that has `settled`.
    settled_pid: Option<u32>,
    /// What the edits started from, when a save for a restart that failed has put them into the
    /// file before the daemon had them.
    base: Option<VoxidConfig>,
    state: CommitState,
    /// Kind of the commit that was sent last.
    step: Step,
    /// Whether that was a [`LiveCommitPayload`].
    was_sent_live: bool,
    /// The daemon has once not run the current [`Step::Rest`], for an unknown reason.
    is_rest_resent: bool,
    recovery_wait: RecoveryWait,
    /// How often the daemon has not taken the current silences.
    silence_failures: u8,
    /// How often in a row the daemon had another configuration than expected.
    conflicts: u8,
    /// Whether the last commit met such a conflict.
    met_conflict: bool,
    /// What the daemon has not taken after all attempts.
    refused_silences: Vec<Silence>,
    /// `false` when nothing was sent since the configuration of the daemon was known.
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

impl BackgroundCommit {
    fn is_in_flight(&self) -> bool {
        matches!(self.state, CommitState::Sent { outcome: None, .. })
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
        is_other_process(self.daemon_pid, pid)
    }

    /// Counts that the daemon has not taken the silences of `sent`, and gives up in the end.
    fn count_silence_failure(&mut self, sent: &VoxidConfig) {
        self.silence_failures = self.silence_failures.saturating_add(1);
        if self.silence_failures > MAX_RESENDS {
            self.silence_failures = 0;
            self.conflicts = 0;
            self.refused_silences.extend(silences(&self.settled, sent));
        }
    }

    fn drop_stops(&mut self) {
        self.stops.clear();
        self.unconfirmed_stop = None;
    }

    fn sent(&self) -> &VoxidConfig {
        match &self.state {
            CommitState::Sent { sent, .. }
            | CommitState::Unknown { sent }
            | CommitState::Reading { sent }
            | CommitState::Waiting { sent, .. } => sent,
        }
    }
}

enum Job {
    Commit(Box<CommitJob>),
    Stop(HeldStop),
}

struct CommitJob {
    config: VoxidConfig,
    expected_revision: u64,
    /// The same change as `config`, when a live request can carry all of it.
    live: Option<LiveCommitPayload>,
    /// Process that the commit is for.
    daemon_pid: Option<u32>,
    runtime_dir: PathBuf,
}

impl CommitJob {
    fn is_for_another_daemon(&self) -> bool {
        is_other_process(self.daemon_pid, read_daemon_lock_pid(&self.runtime_dir))
    }
}

fn is_other_process(known: Option<u32>, now: Option<u32>) -> bool {
    known.is_some() && now.is_some() && known != now
}

enum JobResult {
    Commit(CommitOutcome),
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
            .name("voxid-commit".to_string())
            .spawn(move || {
                while let Ok(job) = job_rx.recv() {
                    let result = match job {
                        Job::Commit(job) => JobResult::Commit(send_commit(&endpoint, *job)),
                        Job::Stop(stop) => {
                            // A new client does not repeat its first request.
                            let mut client = PersistentIpcClient::new(endpoint.clone());
                            JobResult::Stop(Box::new(client.send(&stop.request())))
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

/// Carries out `job` within [`ANSWER_WAIT_MS`]. A client that is new does not repeat its first
/// request, so no request here reaches the daemon twice.
fn send_commit(endpoint: &IpcEndpoint, job: CommitJob) -> CommitOutcome {
    let started = Instant::now();
    let new_client = || {
        let wait = Duration::from_millis(ANSWER_WAIT_MS)
            .saturating_sub(started.elapsed())
            .max(Duration::from_millis(1));
        PersistentIpcClient::new(endpoint.clone()).with_timeouts(wait, wait)
    };
    if job.is_for_another_daemon() {
        return CommitOutcome::Conflict;
    }
    if let Some(live) = job.live {
        return match new_client().send(&IpcRequest::LiveCommit(live)) {
            Ok(IpcResponse::Ack(ack)) => CommitOutcome::Accepted {
                config: Box::new(job.config),
                revision: Some(ack.config_revision),
            },
            Ok(IpcResponse::Ok) => CommitOutcome::Accepted {
                config: Box::new(job.config),
                revision: None,
            },
            Ok(IpcResponse::RevisionMismatch(_)) => CommitOutcome::Conflict,
            answer => failed_commit(answer),
        };
    }
    match new_client().send(&IpcRequest::Status) {
        Ok(IpcResponse::Status(status)) => {
            if status.config_revision != job.expected_revision || job.is_for_another_daemon() {
                return CommitOutcome::Conflict;
            }
        }
        answer => return failed_commit(answer),
    }
    let mut client = new_client();
    let request = IpcRequest::CommitConfig {
        config: Box::new(job.config.clone()),
    };
    let config = match client.send(&request) {
        Ok(IpcResponse::Config(config)) => Box::new(config.normalized()),
        // An older daemon confirms without the configuration.
        Ok(answer) if !matches!(answer, IpcResponse::Error { .. }) => Box::new(job.config),
        answer => return failed_commit(answer),
    };
    let revision = match client.send(&IpcRequest::Status) {
        Ok(IpcResponse::Status(status)) => Some(status.config_revision),
        _ => None,
    };
    CommitOutcome::Accepted { config, revision }
}

fn failed_commit(answer: Result<IpcResponse, EngineError>) -> CommitOutcome {
    let (code, message) = match answer {
        Ok(IpcResponse::Error { code, message }) => (Some(code), message),
        Ok(_) => (None, "unexpected IPC response to a commit".to_string()),
        Err(EngineError::Ipc(_) | EngineError::NotRunning) => return CommitOutcome::Unknown,
        Err(err) => (None, err.to_string()),
    };
    CommitOutcome::Refused { code, message }
}

/// What makes the daemon that runs `settled` run `target`, when a live request can carry it all.
fn live_payload(
    settled: &VoxidConfig,
    target: &VoxidConfig,
    revision: u64,
) -> Option<LiveCommitPayload> {
    let ReconcilePlan::LiveCommands {
        commands,
        output_driver_toggles,
        input_driver_toggles,
    } = EngineReconciler::diff(settled, target).ok()?
    else {
        return None;
    };
    let payload = GuiEngineBridge::build_live_commit_payload(
        settled,
        target,
        revision,
        &commands,
        &input_driver_toggles,
        &output_driver_toggles,
    )?;
    let reached = voxid::engine::config_after_live_commit(settled, &payload).ok()?;
    (reached.normalized() == *target).then_some(payload)
}

/// Whether `next` changes a device other than the inputs of the decks.
fn has_other_device_change(current: &VoxidConfig, next: &VoxidConfig) -> bool {
    let inputs = |cfg: &VoxidConfig| -> Vec<InputDevice> {
        let inputs = cfg.inputs.iter();
        inputs
            .filter(|input| !input.source_kind.is_deck())
            .cloned()
            .collect()
    };
    let (known, wanted) = (inputs(current), inputs(next));
    known.len() != wanted.len()
        || current.outputs.len() != next.outputs.len()
        || current.audio != next.audio
        || current.monitor_device != next.monitor_device
        || known
            .iter()
            .zip(&wanted)
            .any(|(a, b)| a.enabled != b.enabled || a.id != b.id || is_other_input(a, b))
        || current
            .outputs
            .iter()
            .zip(&next.outputs)
            .any(|(a, b)| a.enabled != b.enabled || a.id != b.id || is_other_output(a, b))
}

/// Whether two states of an input stand for different devices.
fn is_other_input(a: &InputDevice, b: &InputDevice) -> bool {
    a.source_kind != b.source_kind
        || a.driver_device != b.driver_device
        || a.app_selector != b.app_selector
}

fn is_other_output(a: &OutputDevice, b: &OutputDevice) -> bool {
    a.target_kind != b.target_kind || a.driver_device != b.driver_device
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
    pub const fn is_background_commit_pending(&self) -> bool {
        self.background_commit.is_some()
    }

    /// Whether the daemon carries out a change in the background, or has not reported on it yet.
    pub(crate) const fn is_applying_changes(&self) -> bool {
        self.loading_over.is_some()
    }

    /// What to show while [`Self::is_applying_changes`]. The first line tells the most.
    pub(crate) fn applying_labels(&self) -> Vec<String> {
        if !self.is_applying_changes() {
            return Vec::new();
        }
        let mut labels = Vec::new();
        if let Some(commit) = &self.background_commit {
            let removed = commit_steps::removed_devices(&commit.settled, &self.config);
            labels.extend(removed.map(|name| format!("Removing {name}...")));
        }
        let waiting = self.background_commit.as_ref();
        if let Some(label) = waiting.and_then(|commit| commit.recovery_wait.label()) {
            labels.push(label.to_string());
            return labels;
        }
        labels.push(
            if self.background_reasons.devices {
                "Applying audio device changes... Other changes take effect after this."
            } else {
                "Loading audio..."
            }
            .to_string(),
        );
        labels
    }

    /// How the device `id` differs from what the daemon runs.
    pub(crate) fn pending_device_change(
        &self,
        kind: DeviceKind,
        id: &str,
    ) -> Option<PendingDeviceChange> {
        let (daemon, refused) = match (&self.background_commit, &self.unsettled) {
            (Some(commit), _) => (&commit.settled, Some(commit.refused_silences.as_slice())),
            (None, Some(daemon)) => (daemon, None),
            (None, None) => return None,
        };
        let is_refused = silences(daemon, &self.config).iter().any(|silence| {
            silence.is_of(kind, id) && refused.is_none_or(|refused| refused.contains(silence))
        });
        if is_refused {
            return Some(PendingDeviceChange::NotApplied);
        }
        // `None` for the daemon stands for a device that it does not have yet.
        let (enabled, muted, is_other) = match kind {
            DeviceKind::Input => {
                let (now, known) = (
                    commit_steps::input(&self.config, id)?,
                    commit_steps::input(daemon, id),
                );
                (
                    (known.map(|input| input.enabled), now.enabled),
                    (known.map(|input| input.mute), now.mute),
                    known.is_none_or(|known| is_other_input(known, now)),
                )
            }
            DeviceKind::Output => {
                let (now, known) = (
                    commit_steps::output(&self.config, id)?,
                    commit_steps::output(daemon, id),
                );
                (
                    (known.map(|output| output.enabled), now.enabled),
                    (known.map(|output| output.mute), now.mute),
                    known.is_none_or(|known| is_other_output(known, now)),
                )
            }
        };
        match (enabled, muted) {
            ((Some(true), false), _) => Some(PendingDeviceChange::TurningOff),
            (_, (Some(false), true)) => Some(PendingDeviceChange::MutePending),
            ((Some(false), true), _) => Some(PendingDeviceChange::Applying),
            _ => is_other.then_some(PendingDeviceChange::Applying),
        }
    }

    /// Whether the daemon may still play something that the screen shows as off, muted or removed.
    /// It may already run what was sent, such as a device that was turned on and then off again.
    pub(crate) fn is_silencing(&self) -> bool {
        self.background_commit.as_ref().is_some_and(|commit| {
            [&commit.settled, commit.sent()].into_iter().any(|daemon| {
                commit_steps::removes_an_active_device(daemon, &self.config)
                    || silences(daemon, &self.config)
                        .iter()
                        .any(|silence| !commit.refused_silences.contains(silence))
            })
        })
    }

    /// Whether the file of a deck track or an SE pad has changed and is not known to have loaded.
    pub(crate) fn is_deck_item_loading(&self, kind: FaultedSourceKind, id: &str) -> bool {
        self.loading_over.as_ref().is_some_and(|before| {
            deck_item_path(&self.config, kind, id) != deck_item_path(before, kind, id)
        })
    }

    /// Fails while a commit is pending. An operation that changes something before it sends its
    /// request calls this first.
    pub(crate) fn ensure_not_loading(&self) -> Result<(), EngineError> {
        if self.is_background_commit_pending() {
            let message = if self.background_reasons.devices {
                APPLYING_MESSAGE
            } else {
                LOADING_MESSAGE
            };
            return Err(EngineError::Ipc(message.to_string()));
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

    /// Returns why changing the configuration to `next` must not wait for the daemon, if so.
    /// `is_external` is set for a change of `config.toml` by another program, for which the daemon
    /// has opened the devices already.
    pub(super) fn background_reasons_of(
        &self,
        next: &VoxidConfig,
        is_external: bool,
    ) -> Result<Option<BackgroundReasons>, EngineError> {
        if self.mode != RuntimeMode::AttachedClient || self.runtime.is_some() {
            return Ok(None);
        }
        let plan = EngineReconciler::diff(&self.config, next)?;
        let mut reasons = BackgroundReasons::of(&self.config, next, &plan);
        reasons.devices &= !is_external;
        let is_needed =
            self.is_background_commit_pending() || self.unsettled.is_some() || !reasons.is_none();
        Ok(is_needed.then_some(reasons))
    }

    /// Takes over a valid configuration, and lets the thread send it unless a commit is waiting.
    pub(super) fn commit_in_background(
        &mut self,
        next: &VoxidConfig,
        reasons: BackgroundReasons,
    ) -> Result<(), EngineError> {
        let is_restarting =
            self.daemon_lifecycle_state == crate::tray::DaemonLifecycleState::Restarting;
        if is_restarting && !reasons.audio_files {
            return self.keep_until_restarted(next, reasons);
        }
        self.ensure_daemon_attached()?;
        let next = EngineReconciler::sync_endpoints(&self.config, next)?;
        if self.is_background_commit_pending() {
            if self.config != next {
                self.config = next;
                self.mark_dirty();
                self.background_reasons = self.background_reasons.join(reasons);
            }
            return Ok(());
        }
        // An earlier request ran out of time, so the daemon is read before anything is sent.
        let is_unknown = self.poll.is_daemon_config_unknown();
        self.start_background_commit(reasons);
        self.config = next;
        self.mark_dirty();
        if !is_unknown {
            self.send_next_step();
        }
        Ok(())
    }

    /// Keeps a change of the devices that is made while the daemon restarts. The new daemon gets it
    /// after the restart, and the old one when the restart fails.
    fn keep_until_restarted(
        &mut self,
        next: &VoxidConfig,
        reasons: BackgroundReasons,
    ) -> Result<(), EngineError> {
        let next = EngineReconciler::sync_endpoints(&self.config, next)?;
        if self.set_aside.is_none() {
            self.start_background_commit(reasons);
            let commit = self.background_commit.take();
            self.set_aside = commit.zip(self.loading_over.take());
        }
        self.config = next;
        self.mark_dirty();
        Ok(())
    }

    /// Sends the silences again that the daemon has not taken, once its configuration is known.
    pub(super) fn retry_unsettled(&mut self) -> bool {
        if self.unsettled.is_none() || self.is_background_commit_pending() {
            return false;
        }
        self.start_background_commit(BackgroundReasons::default());
        true
    }

    fn start_background_commit(&mut self, reasons: BackgroundReasons) {
        let known = self.config.normalized();
        let is_retry = self.unsettled.is_some();
        let settled = self.unsettled.take().unwrap_or_else(|| known.clone());
        self.poll.postpone_reattach();
        self.loading_over.get_or_insert(known);
        self.background_reasons = BackgroundReasons {
            // What the daemon has not taken is a change of devices.
            devices: !reasons.audio_files || reasons.devices,
            ..reasons
        };
        let daemon_pid = read_daemon_lock_pid(&self.runtime_dir);
        self.background_commit = Some(BackgroundCommit {
            state: CommitState::Unknown {
                sent: settled.clone(),
            },
            settled,
            // The file has the silences that the daemon refused, so it is no base to tell them.
            is_exact: !self.pending_save || is_retry,
            settled_pid: daemon_pid,
            base: None,
            step: Step::Rest,
            was_sent_live: false,
            is_rest_resent: false,
            recovery_wait: RecoveryWait::None,
            silence_failures: 0,
            conflicts: 0,
            met_conflict: false,
            refused_silences: Vec::new(),
            sent_any: false,
            stops: Vec::new(),
            sending_stops: Vec::new(),
            unconfirmed_stop: None,
            daemon_pid,
            worker: None,
        });
    }

    /// Sends the next part of the difference between the screen and the daemon. Returns `false`
    /// when nothing is left to send.
    fn send_next_step(&mut self) -> bool {
        let revision = self.config_revision;
        let next = self.config.normalized();
        let Some(commit) = &mut self.background_commit else {
            return false;
        };
        let Some((step, target)) = next_step(&commit.settled, &next, &commit.refused_silences)
        else {
            return false;
        };
        if step == Step::Rest && commit.recovery_wait.is_waiting() {
            commit.state = CommitState::Waiting {
                sent: commit.settled.clone(),
                screen: Box::new(self.config.clone()),
            };
            return true;
        }
        let job = CommitJob {
            config: target.clone(),
            expected_revision: revision,
            live: live_payload(&commit.settled, &target, revision),
            daemon_pid: commit.settled_pid,
            runtime_dir: self.runtime_dir.clone(),
        };
        let is_live = job.live.is_some();
        let is_sent = commit.send(&self.endpoint, Job::Commit(Box::new(job)));
        commit.base = None;
        commit.step = step;
        commit.was_sent_live = is_live;
        commit.sent_any = true;
        commit.state = CommitState::Sent {
            sent: target,
            // Without a thread nothing reached the daemon.
            outcome: (!is_sent).then(|| CommitOutcome::Refused {
                code: None,
                message: "could not start the thread that sends the change".to_string(),
            }),
        };
        self.poll.wait_for_background_commit(is_sent);
        true
    }

    /// Holds `stop` when the daemon cannot take it now. Returns `false` when it must be sent as
    /// usual.
    pub(super) fn hold_stop(&mut self, stop: HeldStop) -> Result<bool, EngineError> {
        if self.holds_stop(|held| held.has_same_target(&stop)) {
            return Ok(true);
        }
        if self.background_commit.is_none() {
            return Ok(false);
        }
        self.ensure_daemon_attached()?;
        if let Some(commit) = &mut self.background_commit {
            commit.stops.push(stop);
        }
        Ok(true)
    }

    /// Also looks at the stops set aside during a restart, which may fail and leave the daemon.
    fn holds_stop(&self, wanted: impl Fn(&HeldStop) -> bool) -> bool {
        let set_aside = self.set_aside.as_ref().map(|(commit, _)| commit);
        self.background_commit
            .as_ref()
            .or(set_aside)
            .is_some_and(|commit| commit.holds(wanted))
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
        let set_aside = self.set_aside.as_mut().map(|(commit, _)| commit);
        let Some(commit) = self.background_commit.as_mut().or(set_aside) else {
            return;
        };
        if !commit.has_stops() {
            return;
        }
        let pid = read_daemon_lock_pid(&self.runtime_dir);
        if !voxid::engine::is_runtime_lock_held(&self.runtime_dir) || commit.is_replaced_by(pid) {
            commit.drop_stops();
        }
    }

    /// Saves the configuration of the screen without asking the daemon, which reads the file when
    /// it starts. Sets the commit aside, in case the restart fails and the daemon goes on.
    pub(super) fn save_and_set_aside_background_commit(&mut self) -> Result<(), EngineError> {
        let written_before = self.last_written_config();
        let cfg = self.config.normalized();
        self.save_config_and_record(&cfg)?;
        self.pending_save = false;
        self.last_dirty_at = None;
        if let Some(mut commit) = self.background_commit.take() {
            commit
                .base
                .get_or_insert_with(|| written_before.unwrap_or_else(|| commit.settled.clone()));
            if matches!(commit.state, CommitState::Reading { .. }) {
                // The restart drops the question.
                commit.state = CommitState::Unknown {
                    sent: commit.sent().clone(),
                };
            }
            self.set_aside = self.loading_over.take().map(|before| (commit, before));
        }
        self.poll.wait_for_background_commit(false);
        Ok(())
    }

    /// Goes on with the commit and the held stops after a restart that failed.
    pub(super) fn resume_background_commit(&mut self) {
        let Some((commit, before)) = self.set_aside.take() else {
            return;
        };
        self.poll.wait_for_background_commit(commit.is_in_flight());
        self.background_commit = Some(commit);
        self.loading_over = Some(before);
    }

    /// Shuts down when the process ends without a request to quit. The daemon still gets the held
    /// stop of the recording and what silences the devices that should be silent, which it can
    /// carry out after this process has ended.
    pub fn shutdown_at_exit(&mut self) -> Result<(), EngineError> {
        self.drop_stops_of_ended_daemon();
        let is_stop_due = self.is_recording_stop_held();
        self.shutdown_and_send(is_stop_due)
    }

    /// Shuts down and leaves the daemon running, without the devices that should be silent.
    pub(crate) fn shutdown_silencing(&mut self) -> Result<(), EngineError> {
        self.shutdown_and_send(false)
    }

    fn shutdown_and_send(&mut self, is_stop_due: bool) -> Result<(), EngineError> {
        // Each goes on a connection of its own, because the daemon gives up a connection whose
        // answers nobody takes.
        let silencing = self.silencing_commands();
        let result = self.shutdown();
        let deadline = Instant::now() + EXIT_SEND_WAIT;
        let time_left = || {
            let left = deadline.saturating_duration_since(Instant::now());
            (!left.is_zero()).then_some(left)
        };
        for command in silencing {
            let Some(left) = time_left() else {
                break;
            };
            let request = IpcRequest::SendCommand(command);
            let _ = voxid::engine::write_ipc_request(&self.endpoint, &request, left);
        }
        if is_stop_due && let Some(left) = time_left() {
            let request = IpcRequest::StopRecording;
            let _ = voxid::engine::post_ipc_request(&self.endpoint, &request, left);
        }
        result
    }

    fn silencing_commands(&self) -> Vec<EngineCommand> {
        match (&self.background_commit, &self.unsettled) {
            (Some(commit), _) => {
                // Without an answer to it, the daemon may not run what was sent.
                let older = (!commit.is_in_flight()).then_some(&commit.settled);
                commit_steps::silencing_commands(commit.sent(), older, &self.config)
            }
            (None, Some(daemon)) => commit_steps::silencing_commands(daemon, None, &self.config),
            (None, None) => Vec::new(),
        }
    }

    pub(super) fn drop_background_commit(&mut self) {
        self.background_commit = None;
        self.set_aside = None;
        self.unsettled = None;
        self.loading_over = None;
        self.poll.wait_for_background_commit(false);
    }

    /// Follows a `Status` answer while a commit is pending.
    pub(super) fn follow_status_of_background_commit(&mut self, status: &AudioEngineStatus) {
        let pid = read_daemon_lock_pid(&self.runtime_dir);
        let Some(commit) = &mut self.background_commit else {
            return;
        };
        if commit.is_in_flight() {
            return;
        }
        if commit.is_replaced_by(pid) {
            commit.drop_stops();
        }
        commit.daemon_pid = pid.or(commit.daemon_pid);
        if let Some(stop) = commit.unconfirmed_stop.take() {
            let is_same_session = matches!(&stop, HeldStop::Recording { path }
                if path.is_none() || path == status.recording_session_path());
            if status.recording_active && is_same_session {
                commit.stops.push(stop);
            } else {
                self.stops_ended
                    .push(StopOutcome::RecordingStopped(Box::new(status.clone())));
            }
        }
        commit.send_stops(&self.endpoint);
        self.read_config_for_background_commit();
    }

    /// Asks for the configuration of the daemon after a commit whose result is unknown.
    pub(super) fn read_config_for_background_commit(&mut self) {
        let Some(commit) = &mut self.background_commit else {
            return;
        };
        if commit.has_stops()
            || matches!(
                commit.state,
                CommitState::Sent { .. } | CommitState::Waiting { .. }
            )
            || self.poll.is_reattaching()
        {
            return;
        }
        commit.state = CommitState::Reading {
            sent: commit.sent().clone(),
        };
        self.poll.expect_known_config();
        self.ask_for_settled_daemon_config();
    }

    /// Takes the results of the thread, and lays the edits of the screen over what the daemon
    /// runs. While something is dragged, only the held stops go on.
    pub(crate) fn poll_background_commit(&mut self, is_dragging: bool) -> BackgroundCommitNews {
        let mut news = BackgroundCommitNews::default();
        self.receive_results();
        news.stops = std::mem::take(&mut self.stops_ended);
        let Some(commit) = &mut self.background_commit else {
            return news;
        };
        if matches!(
            commit.state,
            CommitState::Sent {
                outcome: Some(_),
                ..
            } | CommitState::Waiting { .. }
        ) {
            commit.send_stops(&self.endpoint);
        }
        // Showing a stop may edit the layout, which then goes out with the next commit.
        if is_dragging || commit.has_stops() || !news.stops.is_empty() {
            return news;
        }
        let outcome = match &mut commit.state {
            CommitState::Sent { outcome, .. } => outcome.take(),
            CommitState::Unknown { .. } => None,
            CommitState::Reading { .. } => {
                self.take_in_read_config(&mut news);
                return news;
            }
            CommitState::Waiting { .. } => {
                self.go_on_with_recovery_wait(&mut news);
                return news;
            }
        };
        let sent = commit.sent().clone();
        match outcome {
            Some(CommitOutcome::Accepted { config, revision }) => {
                match commit.step {
                    Step::Mute | Step::TurnOff => commit.silence_failures = 0,
                    Step::Rest => {
                        commit.is_rest_resent = false;
                        commit.recovery_wait = RecoveryWait::None;
                    }
                }
                commit.conflicts = 0;
                // Only a full commit brings what no live request carries.
                commit.is_exact |= !commit.was_sent_live;
                if let Some(revision) = revision {
                    self.config_revision = revision;
                }
                let ours = self.config.normalized();
                let (next, dropped) = lay_over(&sent, &ours, &config, &ours);
                self.announce_dropped_edits(&dropped);
                self.go_on_with(next, *config, &mut news);
            }
            Some(CommitOutcome::Refused { code, message }) => {
                let settled = commit.settled.clone();
                if commit.waits_for_recovery(code.as_deref(), self.poll.now_ms()) {
                    self.begin_recovery_wait();
                } else if commit.step == Step::Rest {
                    news.refused = Some(message);
                    self.take_back(&sent, settled, &mut news);
                } else {
                    commit.count_silence_failure(&sent);
                    let ours = self.config.normalized();
                    self.go_on_with(ours, settled, &mut news);
                }
            }
            Some(CommitOutcome::Unknown | CommitOutcome::Conflict) | None => {}
        }
        news
    }

    /// Returns after the daemon has taken every change, or the reason why it refused one. For tests
    /// that have no ticks and whose daemon answers.
    #[doc(hidden)]
    pub fn finish_background_commit_for_test(&mut self) -> Result<(), EngineError> {
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut refused = None;
        while self.is_background_commit_pending() {
            assert!(Instant::now() < deadline, "the commit never ends");
            self.receive_daemon_answers_now();
            let is_unknown = self
                .background_commit
                .as_ref()
                .is_some_and(|commit| matches!(commit.state, CommitState::Unknown { .. }));
            if is_unknown
                && let Some(Ok(IpcResponse::Status(status))) =
                    self.exchange(PollKind::Status, true, || IpcRequest::Status)
            {
                self.observe_ipc_answer(&status);
            }
            let is_waiting = |commit: &BackgroundCommit| commit.recovery_wait.is_waiting();
            if self.background_commit.as_ref().is_some_and(is_waiting) {
                self.poll_io_diagnostics(true);
            }
            refused = self.poll_background_commit(false).refused.or(refused);
            std::thread::sleep(Duration::from_millis(2));
        }
        refused.map_or(Ok(()), |message| Err(EngineError::Ipc(message)))
    }

    fn receive_results(&mut self) {
        loop {
            let Some(commit) = &mut self.background_commit else {
                return;
            };
            let Some(worker) = &commit.worker else {
                return;
            };
            let result = match worker.results.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    commit.worker = None;
                    if !commit.is_in_flight() {
                        return;
                    }
                    JobResult::Commit(CommitOutcome::Unknown)
                }
            };
            match result {
                JobResult::Commit(CommitOutcome::Conflict) => {
                    commit.met_conflict = true;
                    commit.conflicts = commit.conflicts.saturating_add(1);
                    commit.state = CommitState::Unknown {
                        sent: commit.sent().clone(),
                    };
                    self.poll.wait_for_background_commit(false);
                    self.poll.note_answer_elsewhere();
                    // With a held stop, the next `Status` tells first whose recording runs.
                    self.read_config_for_background_commit();
                }
                JobResult::Commit(CommitOutcome::Unknown) => {
                    commit.state = CommitState::Unknown {
                        sent: commit.sent().clone(),
                    };
                    // Only an answer from now on tells that the daemon is back.
                    self.poll.forget(PollKind::Status);
                    self.poll.wait_for_background_commit(false);
                }
                JobResult::Commit(answer) => {
                    if matches!(answer, CommitOutcome::Accepted { .. }) {
                        self.poll.count_operation();
                    }
                    if let CommitState::Sent { outcome, .. } = &mut commit.state {
                        *outcome = Some(answer);
                    }
                    self.poll.wait_for_background_commit(false);
                    self.poll.note_answer_elsewhere();
                }
                JobResult::Stop(answer) => {
                    if !commit.sending_stops.is_empty() {
                        let stop = commit.sending_stops.remove(0);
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
                if let Some(commit) = &mut self.background_commit {
                    commit.unconfirmed_stop = Some(stop);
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

    /// Goes on after a result that was unknown or a conflict, once the configuration of the daemon
    /// has arrived.
    fn take_in_read_config(&mut self, news: &mut BackgroundCommitNews) {
        let Some(answers) = self.take_reattach_answers() else {
            return;
        };
        let written = self.last_written_config();
        let pid = read_daemon_lock_pid(&self.runtime_dir);
        let Some(commit) = &mut self.background_commit else {
            return;
        };
        let sent = commit.sent().clone();
        let Some((read, status)) = answers else {
            commit.state = CommitState::Unknown { sent };
            return;
        };
        // Another daemon has read the file, and has no edit that is not in it.
        let is_replaced = is_other_process(commit.settled_pid, pid);
        let written = commit.base.as_ref().or(written.as_ref());
        let merge_base = written
            .filter(|_| is_replaced || !commit.is_exact)
            .unwrap_or(&commit.settled);
        let (expected, dropped) = lay_over(merge_base, &sent, &read, &read);
        commit.is_exact = true;
        commit.settled_pid = pid.or(commit.settled_pid);
        let met_conflict = std::mem::take(&mut commit.met_conflict);
        let mut refused = None;
        if commit.sent_any && expected != read {
            match commit.step {
                Step::Mute | Step::TurnOff => {
                    if !met_conflict || commit.conflicts > MAX_RESENDS {
                        if met_conflict {
                            commit.silence_failures = MAX_RESENDS;
                        }
                        commit.count_silence_failure(&sent);
                    }
                }
                Step::Rest if met_conflict => {
                    refused = (commit.conflicts > MAX_RESENDS).then_some(CONFLICT_MESSAGE);
                }
                Step::Rest => {
                    refused = commit.is_rest_resent.then_some(NOT_APPLIED_MESSAGE);
                    commit.is_rest_resent = true;
                }
            }
        }
        if refused.is_some() {
            commit.is_rest_resent = false;
            commit.conflicts = 0;
        }
        self.announce_dropped_edits(&dropped);
        self.adopt_daemon(status);
        if let Some(message) = refused {
            news.refused = Some(message.to_string());
            self.take_back(&sent, read, news);
            return;
        }
        let ours = self.config.normalized();
        let (next, dropped) = lay_over(&sent, &ours, &expected, &ours);
        self.announce_dropped_edits(&dropped);
        self.go_on_with(next, read, news);
    }

    /// Undoes what was sent and keeps the edits made after it.
    fn take_back(
        &mut self,
        sent: &VoxidConfig,
        daemon: VoxidConfig,
        news: &mut BackgroundCommitNews,
    ) {
        if let Some(commit) = &mut self.background_commit {
            commit.recovery_wait = RecoveryWait::None;
        }
        let ours = self.config.normalized();
        let (next, _) = lay_over(sent, &ours, &daemon, &daemon);
        self.go_on_with(next, daemon, news);
    }

    /// Shows `next`. Sends the next part of it when `daemon`, which the daemon runs, differs, and
    /// ends the wait otherwise.
    fn go_on_with(
        &mut self,
        next: VoxidConfig,
        daemon: VoxidConfig,
        news: &mut BackgroundCommitNews,
    ) {
        let ours = self.config.normalized();
        let Some(commit) = &mut self.background_commit else {
            return;
        };
        // Whatever became of a commit, nothing that was silenced plays again on its own.
        let next = commit_steps::keep_silences(next, &silences(&commit.settled, &ours));
        commit.settled = daemon;
        news.config_changed |= ours != next;
        self.config = next;
        if self.send_next_step() {
            self.mark_dirty();
            return;
        }
        let Some(commit) = &mut self.background_commit else {
            return;
        };
        if !commit.is_exact {
            // What no live request carried is sent once it is known what is missing.
            commit.sent_any = false;
            commit.state = CommitState::Unknown {
                sent: commit.settled.clone(),
            };
            self.read_config_for_background_commit();
            return;
        }
        self.end_background_commit(news);
    }

    fn end_background_commit(&mut self, news: &mut BackgroundCommitNews) {
        let daemon = self.background_commit.take().map(|commit| commit.settled);
        // Only silences that the daemon refused are left.
        self.unsettled = daemon.filter(|daemon| *daemon != self.config.normalized());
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
