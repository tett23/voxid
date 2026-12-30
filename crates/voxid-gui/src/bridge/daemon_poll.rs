//! Periodic questions to the attached daemon, asked on their own thread so that the UI never
//! waits for an answer (docs/adr/0243-poll-daemon-off-ui-thread.md).
//!
//! The UI thread hands over a question with `GuiEngineBridge::ask_daemon`, collects the answers
//! once per tick with `GuiEngineBridge::receive_daemon_answers`, and takes each kind where it is
//! shown. The thread sends the questions one after another, over a connection of its own.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use voxid::config_merge::merge_unsaved;
use voxid::engine::is_ipc_timeout_message;

use super::*;
use crate::tray::DaemonLifecycleState;

/// Time without an answer after which the daemon is shown as not responding.
const NOT_RESPONDING_AFTER_MS: u64 = 3_000;

const NOT_RESPONDING_MESSAGE: &str = "the audio daemon is not responding, so nothing was changed; use Restart Daemon if it does not recover";

/// What a question is for. Each kind waits for at most one current answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PollKind {
    Status,
    SeQueues,
    Playback,
    IoDiagnostics,
    Catalog,
    Telemetry,
    Preview,
    ReattachReload,
    ReattachConfig,
    ReattachStatus,
}

impl PollKind {
    /// Whether an operation of the GUI makes an earlier answer wrong. Telemetry continues from a
    /// sequence number, [`DaemonPoll::forget`] drops the answers about a replaced preview, and no
    /// operation connects a device.
    const fn depends_on_operations(self) -> bool {
        !matches!(self, Self::Telemetry | Self::Preview | Self::Catalog)
    }
}

struct PollRequest {
    request: IpcRequest,
    /// Number of operations that had succeeded when the question was asked.
    generation: u64,
}

struct PollAnswer {
    generation: u64,
    result: Result<IpcResponse, EngineError>,
    reconnect_count: u64,
    telemetry_shm_name: Option<String>,
}

/// Ends when it is dropped, or after the answer or the timeout that the thread waits for.
struct Worker {
    requests: Sender<PollRequest>,
    answers: Receiver<PollAnswer>,
}

impl Worker {
    fn spawn(endpoint: IpcEndpoint) -> std::io::Result<Self> {
        let (requests, request_rx) = channel::<PollRequest>();
        let (answer_tx, answers) = channel();
        std::thread::Builder::new()
            .name("voxid-daemon-poll".to_string())
            .spawn(move || {
                let mut client = PersistentIpcClient::new(endpoint);
                while let Ok(PollRequest {
                    request,
                    generation,
                }) = request_rx.recv()
                {
                    let result = client.send(&request);
                    let answer = PollAnswer {
                        generation,
                        result,
                        reconnect_count: client.reconnect_count(),
                        telemetry_shm_name: client
                            .negotiated_telemetry_shm_name()
                            .map(str::to_string),
                    };
                    if answer_tx.send(answer).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { requests, answers })
    }
}

struct Waiting {
    kind: PollKind,
    generation: u64,
    forgotten: bool,
}

struct Answered {
    kind: PollKind,
    generation: u64,
    result: Result<IpcResponse, EngineError>,
}

/// State of the questions on the UI thread.
#[derive(Default)]
pub(super) struct DaemonPoll {
    /// Started by the first question.
    worker: Option<Worker>,
    /// Questions without an answer, in the order the thread sends them.
    waiting: VecDeque<Waiting>,
    answered: Vec<Answered>,
    /// Number of successful operations.
    generation: AtomicU64,
    now_ms: u64,
    unanswered_since_ms: Option<u64>,
    /// Until then the daemon may be decoding audio files, and its silence is not shown
    /// (root ADR 0263).
    patient_until_ms: Option<u64>,
    /// State to return to when the daemon answers again.
    before_silence: Option<DaemonLifecycleState>,
    silence_changed: bool,
    /// Reconnections of the threads that have ended.
    past_reconnects: u64,
    reconnects: u64,
    telemetry_shm_name: Option<String>,
    /// The connected devices may have changed since they were listed (root ADR 0254).
    catalog_outdated: bool,
    master_output_faulted: bool,
    pub(super) reattach_needed: bool,
    reattached: bool,
    /// An operation ended in a timeout after the last question to attach again, so what the daemon
    /// runs is not known.
    answer_lost: AtomicBool,
    /// The current attempt to attach again follows such a timeout.
    reattach_after_timeout: bool,
    /// Configuration of the GUI when it asked for that of the daemon to attach again, or for a
    /// restart of the daemon.
    pub(super) reattach_base: VoxidConfig,
}

impl DaemonPoll {
    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    fn ask(&mut self, endpoint: &IpcEndpoint, kind: PollKind, request: IpcRequest) {
        let generation = self.generation();
        if self.is_waiting_for(kind) {
            return;
        }
        if self.worker.is_none() {
            // Without a thread nothing is asked, and the next question tries again.
            self.worker = Worker::spawn(endpoint.clone()).ok();
        }
        let sent = self.worker.as_ref().is_some_and(|worker| {
            worker
                .requests
                .send(PollRequest {
                    request,
                    generation,
                })
                .is_ok()
        });
        if sent {
            self.unanswered_since_ms.get_or_insert(self.now_ms);
            self.waiting.push_back(Waiting {
                kind,
                generation,
                forgotten: false,
            });
        }
    }

    /// Whether a question of `kind` waits whose answer will still count.
    fn is_waiting_for(&self, kind: PollKind) -> bool {
        self.waiting.iter().any(|waiting| {
            waiting.kind == kind
                && !waiting.forgotten
                && (waiting.generation == self.generation() || !kind.depends_on_operations())
        })
    }

    /// Takes the next answer from the thread and returns its result, keeping it for [`Self::take`].
    fn receive(&mut self) -> Option<Result<(), EngineError>> {
        let answer = match self.worker.as_ref()?.answers.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                self.end_worker();
                return None;
            }
        };
        let waiting = self.waiting.pop_front()?;
        let outcome = answer.result.as_ref().map(|_| ()).map_err(Clone::clone);
        if outcome.is_ok() {
            self.reconnects = self.past_reconnects + answer.reconnect_count;
            self.telemetry_shm_name = answer.telemetry_shm_name;
        }
        // A timeout of the transport is no answer, so the daemon stays silent.
        let still_silent = matches!(outcome, Err(EngineError::Ipc(_))) && self.is_unanswered();
        if !still_silent {
            self.unanswered_since_ms = (!self.waiting.is_empty()).then_some(self.now_ms);
        }
        self.answered.retain(|known| known.kind != waiting.kind);
        if !waiting.forgotten {
            self.answered.push(Answered {
                kind: waiting.kind,
                generation: answer.generation,
                result: answer.result,
            });
        }
        Some(outcome)
    }

    fn is_unanswered(&self) -> bool {
        self.unanswered_since_ms
            .is_some_and(|since| self.now_ms.saturating_sub(since) >= NOT_RESPONDING_AFTER_MS)
    }

    fn is_overdue(&self) -> bool {
        self.is_unanswered()
            && self
                .patient_until_ms
                .is_none_or(|until| self.now_ms >= until)
    }

    /// Allows the daemon the time to decode audio files, from now or no longer.
    pub(super) fn wait_for_deck_commit(&mut self, is_sent: bool) {
        self.patient_until_ms =
            is_sent.then(|| self.now_ms.saturating_add(deck_commit::ANSWER_WAIT_MS));
    }

    /// The daemon has answered a request of another thread, so its silence starts anew.
    pub(super) fn note_answer_elsewhere(&mut self) {
        if let Some(since) = &mut self.unanswered_since_ms {
            *since = self.now_ms;
        }
    }

    /// Whether the questions of an attempt to attach again wait for their answers.
    pub(super) fn is_reattaching(&self) -> bool {
        self.is_waiting_for(PollKind::ReattachStatus)
    }

    /// Drops an attempt to attach again. It starts anew after the deck commit that comes first.
    pub(super) fn postpone_reattach(&mut self) {
        self.reattach_needed |= self.is_reattaching();
        for kind in [
            PollKind::ReattachReload,
            PollKind::ReattachConfig,
            PollKind::ReattachStatus,
        ] {
            self.forget(kind);
        }
    }

    /// The configuration of the daemon is about to be read.
    pub(super) fn expect_known_config(&mut self) {
        *self.answer_lost.get_mut() = false;
        self.reattach_after_timeout = false;
    }

    /// Takes the answer of `kind`, unless an operation succeeded after its question.
    pub(super) fn take(&mut self, kind: PollKind) -> Option<Result<IpcResponse, EngineError>> {
        let at = self.answered.iter().position(|known| known.kind == kind)?;
        let answered = self.answered.swap_remove(at);
        (answered.generation == self.generation() || !kind.depends_on_operations())
            .then_some(answered.result)
    }

    /// Drops the answer of `kind`, also when it has not arrived yet.
    pub(super) fn forget(&mut self, kind: PollKind) {
        self.answered.retain(|known| known.kind != kind);
        for waiting in &mut self.waiting {
            waiting.forgotten |= waiting.kind == kind;
        }
    }

    /// A master output that fails or recovers may have been disconnected or connected.
    pub(super) fn note_master_output_fault(&mut self, faulted: bool) {
        self.catalog_outdated |= self.master_output_faulted != faulted;
        self.master_output_faulted = faulted;
    }

    fn end_worker(&mut self) {
        self.worker = None;
        self.waiting.clear();
        self.past_reconnects = self.reconnects;
    }

    /// Ends the thread and forgets every question, without waiting for the thread. The caller
    /// changes the lifecycle state.
    pub(super) fn stop(&mut self) {
        self.end_worker();
        self.answered.clear();
        self.unanswered_since_ms = None;
        self.patient_until_ms = None;
        self.silence_changed |= self.before_silence.take().is_some();
        self.reattach_needed = false;
        *self.answer_lost.get_mut() |= std::mem::take(&mut self.reattach_after_timeout);
    }

    /// Counts a successful operation, so that the answers to earlier questions are dropped.
    pub(super) fn record_operation(&self, request: &IpcRequest, answer: &IpcResponse) {
        if !request.is_read_only() && !matches!(answer, IpcResponse::Error { .. }) {
            self.count_operation();
        }
    }

    pub(super) fn count_operation(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether the daemon may run an edit that the GUI took for failed, until its configuration has
    /// been read again.
    pub(super) fn is_daemon_config_unknown(&self) -> bool {
        self.reattach_after_timeout || self.answer_lost.load(Ordering::Relaxed)
    }

    /// Remembers a request without an answer. The daemon may carry it out later, so its
    /// configuration is read again when it answers.
    pub(super) fn record_failure(&self, err: &EngineError) {
        if matches!(err, EngineError::Ipc(message) if is_ipc_timeout_message(message)) {
            self.answer_lost.store(true, Ordering::Relaxed);
        }
    }
}

/// Whether `message` reports an operation refused by a daemon that does not respond.
pub(crate) fn is_not_responding_message(message: &str) -> bool {
    message.contains(NOT_RESPONDING_MESSAGE)
}

impl GuiEngineBridge {
    fn may_ask_daemon(&self) -> bool {
        self.mode == RuntimeMode::AttachedClient
            && !self.shut_down
            && self.daemon_lifecycle_state != DaemonLifecycleState::Restarting
    }

    /// Asks the daemon without waiting, unless the same question still waits for its answer.
    pub(super) fn ask_daemon(&mut self, kind: PollKind, request: IpcRequest) {
        if !self.may_ask_daemon() {
            return;
        }
        #[cfg(test)]
        self.attached_request_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.poll.ask(&self.endpoint, kind, request);
    }

    /// Has the devices listed again by the next [`Self::poll_catalog`].
    pub(crate) const fn mark_catalog_outdated(&mut self) {
        self.poll.catalog_outdated = true;
    }

    /// Whether to list the devices now. Stays due while the daemon cannot be asked or still owes
    /// an earlier list.
    pub(super) fn take_catalog_outdated(&mut self) -> bool {
        self.may_ask_daemon()
            && !self.poll.is_waiting_for(PollKind::Catalog)
            && std::mem::take(&mut self.poll.catalog_outdated)
    }

    /// Takes the answer of `kind`, and asks again when `due`.
    pub(super) fn exchange(
        &mut self,
        kind: PollKind,
        due: bool,
        request: impl FnOnce() -> IpcRequest,
    ) -> Option<Result<IpcResponse, EngineError>> {
        let answer = self.poll.take(kind);
        if due {
            self.ask_daemon(kind, request());
        }
        answer
    }

    /// Collects the answers that have arrived and follows whether the daemon responds.
    /// `now_ms` is the clock of the UI.
    pub(crate) fn receive_daemon_answers(&mut self, now_ms: u64) {
        self.poll.now_ms = now_ms;
        if !self.may_ask_daemon() {
            return;
        }
        while let Some(outcome) = self.poll.receive() {
            match outcome {
                Ok(()) => {
                    if let Some(state) = self.poll.before_silence.take() {
                        self.daemon_lifecycle_state = state;
                        self.poll.silence_changed = true;
                    }
                }
                Err(err) => {
                    self.observe_ipc_error(&err);
                    if matches!(err, EngineError::NotRunning) {
                        self.drop_stops_of_ended_daemon();
                    }
                    if !self.is_daemon_silent() && self.poll.before_silence.take().is_some() {
                        self.poll.silence_changed = true;
                    }
                }
            }
        }
        // A pending deck commit takes the answers itself.
        if !self.is_deck_commit_pending() {
            self.finish_reattach();
        }
        if self.poll.is_overdue() && !self.is_daemon_silent() {
            let pid = match self.daemon_lifecycle_state {
                DaemonLifecycleState::Running { pid } => pid,
                _ => read_daemon_lock_pid(&self.runtime_dir),
            };
            let before = std::mem::replace(
                &mut self.daemon_lifecycle_state,
                DaemonLifecycleState::NotResponding { pid },
            );
            self.poll.before_silence = Some(before);
            self.poll.silence_changed = true;
        }
    }

    /// Same as [`Self::receive_daemon_answers`], at the time of the last call of it.
    pub(super) fn receive_daemon_answers_now(&mut self) {
        self.receive_daemon_answers(self.poll.now_ms);
    }

    pub(crate) const fn is_daemon_silent(&self) -> bool {
        matches!(
            self.daemon_lifecycle_state,
            DaemonLifecycleState::NotResponding { .. }
        )
    }

    /// Fails while the daemon does not respond. An operation that changes something before it
    /// sends its request calls this first.
    pub(crate) fn ensure_daemon_responds(&self) -> Result<(), EngineError> {
        if self.is_daemon_silent() {
            return Err(EngineError::Ipc(NOT_RESPONDING_MESSAGE.to_string()));
        }
        Ok(())
    }

    /// Returns `true` once after the daemon stopped or started to respond.
    pub(crate) fn take_silence_change(&mut self) -> bool {
        std::mem::take(&mut self.poll.silence_changed)
    }

    /// Returns how often the polling connection had to be made again. A new value means that
    /// another daemon process may answer now.
    pub(crate) const fn daemon_reconnect_count(&self) -> u64 {
        self.poll.reconnects
    }

    /// Whether a question has no answer yet.
    #[must_use]
    pub fn is_waiting_for_daemon(&self) -> bool {
        !self.poll.waiting.is_empty()
    }

    /// Follows a `Status` answer: a daemon that was lost or replaced is attached again (ADR 0174).
    pub(super) fn observe_ipc_answer(&mut self, status: &AudioEngineStatus) {
        self.remember_status(status.clone());
        if self.is_deck_commit_pending() {
            self.follow_status_of_deck_commit(status);
            return;
        }
        if !self.daemon_lifecycle_state.is_connected()
            || self.poll.reattach_needed
            || self.poll.is_daemon_config_unknown()
        {
            self.begin_reattach();
        }
    }

    /// Asks for the configuration and the state of the daemon that answers now, which may be
    /// another process than before (ADR 0174 section 4). [`Self::take_reattached`] reports the end.
    pub(crate) fn begin_reattach(&mut self) {
        self.poll.reattach_needed = true;
        // Its configuration is laid over that of the daemon by `poll_deck_commit` alone
        // (root ADR 0263).
        if self.is_deck_commit_pending() || self.poll.is_reattaching() {
            return;
        }
        self.poll.reattach_after_timeout |= self.poll.answer_lost.swap(false, Ordering::Relaxed);
        // After a timeout, a save would undo the edit that the daemon may have carried out, so the
        // unsaved edits are laid over the answer instead.
        let saved_config = (self.pending_save && self.poll.reattach_after_timeout)
            .then(|| self.last_written_config())
            .flatten();
        // An edit that only the previous daemon knew must reach the new one before it is read back.
        if self.pending_save && saved_config.is_none() {
            if self.flush_pending_save().is_err() {
                return;
            }
            self.ask_daemon(PollKind::ReattachReload, IpcRequest::ReloadConfig);
        }
        self.poll.reattach_base = saved_config.unwrap_or_else(|| self.config.clone());
        self.ask_for_daemon_config();
    }

    pub(super) fn ask_for_daemon_config(&mut self) {
        self.ask_daemon(PollKind::ReattachConfig, IpcRequest::GetConfig);
        self.ask_daemon(PollKind::ReattachStatus, IpcRequest::Status);
    }

    /// Takes the answers to [`Self::ask_for_daemon_config`] when both have arrived. The inner value
    /// is `None` when the daemon did not answer them.
    pub(super) fn take_reattach_answers(
        &mut self,
    ) -> Option<Option<(VoxidConfig, AudioEngineStatus)>> {
        self.poll
            .answered
            .iter()
            .find(|known| known.kind == PollKind::ReattachStatus)?;
        let _ = self.poll.take(PollKind::ReattachReload);
        let config = self.poll.take(PollKind::ReattachConfig);
        let status = self.poll.take(PollKind::ReattachStatus);
        Some(match (config, status) {
            (Some(Ok(IpcResponse::Config(config))), Some(Ok(IpcResponse::Status(status)))) => {
                Some((config.normalized(), status))
            }
            _ => None,
        })
    }

    /// Takes over the daemon when both answers have arrived. Otherwise the next `Status` answer
    /// starts again. Edits made since the question stay on top of the answer (root ADR 0241).
    fn finish_reattach(&mut self) {
        let Some(Some((daemon_config, status))) = self.take_reattach_answers() else {
            return;
        };
        let Some(merged) = self.merge_edits_since_reattach(&daemon_config) else {
            return;
        };
        // The daemon carried out an edit that the GUI took for failed, so it is in no file yet.
        let regained =
            std::mem::take(&mut self.poll.reattach_after_timeout) && self.config != merged;
        self.config = merged;
        // An edit that is already in the file still has to reach the daemon, which a save does.
        if regained || (self.config != daemon_config && !self.pending_save) {
            self.mark_dirty();
        }
        self.adopt_daemon(status);
        self.ask_daemon(PollKind::IoDiagnostics, IpcRequest::IoDiagnostics);
        if regained {
            // On an error the edit stays pending for the debounced save.
            let _ = self.flush_pending_save();
        }
    }

    /// Follows the daemon that answered, whose configuration is already taken over.
    pub(super) fn adopt_daemon(&mut self, status: AudioEngineStatus) {
        self.config_revision = status.config_revision;
        let running = DaemonLifecycleState::Running {
            pid: read_daemon_lock_pid(&self.runtime_dir),
        };
        let same_process = self.daemon_lifecycle_state == running;
        let telemetry_shm_name = self.poll.telemetry_shm_name.clone();
        self.open_telemetry(telemetry_shm_name.as_deref(), same_process);
        self.daemon_lifecycle_state = running;
        self.remember_status(status);
        self.poll.reattach_needed = false;
        self.poll.reattached = true;
    }

    /// Calls `send` with `desired`, laid over the configuration of the daemon when that may have an
    /// edit that the GUI took for failed, so that the next edit does not undo it (root ADR 0241).
    pub(super) fn over_unknown_daemon_config<T>(
        &mut self,
        desired: VoxidConfig,
        send: impl FnOnce(&mut Self, VoxidConfig) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        if self.mode != RuntimeMode::AttachedClient || !self.poll.is_daemon_config_unknown() {
            return send(self, desired);
        }
        let (remote, revision) = self.fetch_daemon_config()?;
        let base = self.base_of_unsaved_edits();
        let merged = merge_unsaved(&base, &desired.normalized(), &remote)
            .map_err(|err| EngineError::InvalidConfig(err.to_string()))?;
        self.announce_dropped_edits(&merged.dropped_keys);
        let written = self.last_written_config();
        let result = self.over_daemon_config(remote, revision, &base, |bridge| {
            send(bridge, merged.config)
        });
        // What the daemon regained is in no file yet.
        if result.is_err() && written.as_ref() != Some(&self.config) {
            self.mark_dirty();
        }
        result
    }

    /// Calls `send` with `remote`, the configuration of the daemon, as that of the GUI. When it
    /// fails, the edits since `base` are laid over `remote`, because they may be only here.
    fn over_daemon_config<T>(
        &mut self,
        remote: VoxidConfig,
        revision: u64,
        base: &VoxidConfig,
        send: impl FnOnce(&mut Self) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let kept = merge_unsaved(base, &self.config, &remote)
            .map_err(|err| EngineError::InvalidConfig(err.to_string()))?
            .config;
        self.config = remote;
        self.config_revision = revision;
        let result = send(self);
        if result.is_err() {
            self.config = kept;
        }
        result
    }

    /// Sends `desired` once more after another client changed the configuration of the daemon.
    pub(super) fn resync_and_retry_commit(
        &mut self,
        desired: VoxidConfig,
    ) -> Result<(), EngineError> {
        let (remote, revision) = self.fetch_daemon_config()?;
        let base = self.base_of_unsaved_edits();
        self.over_daemon_config(remote, revision, &base, |bridge| {
            bridge.retry_commit(desired)
        })
    }

    fn base_of_unsaved_edits(&self) -> VoxidConfig {
        self.pending_save
            .then(|| self.last_written_config())
            .flatten()
            .unwrap_or_else(|| self.config.clone())
    }

    /// Lays the edits made since `reattach_base` over the configuration of the daemon.
    fn merge_edits_since_reattach(&mut self, daemon_config: &VoxidConfig) -> Option<VoxidConfig> {
        let merged = merge_unsaved(&self.poll.reattach_base, &self.config, daemon_config).ok()?;
        self.announce_dropped_edits(&merged.dropped_keys);
        Some(merged.config)
    }

    /// Takes over the configuration of the daemon that a restart started, and sends it the edits
    /// made during the restart. The deadline of their save does not move (root ADR 0241).
    pub(super) fn take_in_restarted_daemon(&mut self, daemon_config: VoxidConfig) {
        let target = self
            .merge_edits_since_reattach(&daemon_config)
            .unwrap_or_else(|| self.config.clone());
        if target == daemon_config {
            self.config = daemon_config;
            return;
        }
        let dirty_at = self.last_dirty_at.filter(|_| self.pending_save);
        self.config = daemon_config;
        if self.commit(target.clone()).is_err() {
            // The save sends the edits again.
            self.config = target;
            self.mark_dirty();
        }
        if dirty_at.is_some() {
            self.last_dirty_at = dirty_at;
        }
    }

    /// Returns `true` once after [`Self::begin_reattach`] has succeeded.
    pub(crate) fn take_reattached(&mut self) -> bool {
        std::mem::take(&mut self.poll.reattached)
    }
}
