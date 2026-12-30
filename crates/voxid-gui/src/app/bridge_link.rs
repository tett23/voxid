//! Where the engine bridge connects to, and the progress of a reconnection (root ADR 0240).

use std::path::PathBuf;

use voxid::ui_state::OperationId;

#[cfg(not(target_family = "wasm"))]
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
#[cfg(not(target_family = "wasm"))]
use std::sync::{Arc, Mutex};
#[cfg(not(target_family = "wasm"))]
use std::thread::JoinHandle;
#[cfg(not(target_family = "wasm"))]
use std::time::Duration;

#[cfg(not(target_family = "wasm"))]
use voxid::engine::{EngineError, HelloFailure};

#[cfg(not(target_family = "wasm"))]
use crate::bridge::{
    CliDaemonRestartController, CliServiceStopper, DAEMON_AUTOSTART_TIMEOUT,
    DaemonRestartController, DaemonSpawnerFn, GuiEngineBridge, PreparedBridgeReinit,
    ServiceStopper, find_daemon, run_restart_controller,
};
use crate::bridge::{DaemonLogOpener, OsDaemonLogOpener};
use crate::tray::{DaemonLifecycleState, RemainingDaemon};
use voxid::daemon::ExpectedDaemon;

/// Wait before each automatic attempt to attach (root ADR 0253 section 6).
#[cfg(not(target_family = "wasm"))]
const AUTO_ATTACH_INTERVAL: Duration = Duration::from_secs(2);

/// Exchange with the thread that tries to attach while no bridge is connected (root ADR 0253).
#[cfg(not(target_family = "wasm"))]
struct AutoAttach {
    events: Receiver<AutoAttachEvent>,
    /// Dropping it ends a thread that waits for its next attempt at once. `None` once stopped.
    stop: Option<Sender<()>>,
    /// Kept to see whether the thread has ended. The UI thread never joins it.
    thread: JoinHandle<()>,
}

#[cfg(not(target_family = "wasm"))]
pub(crate) enum AutoAttachEvent {
    Attached(Box<PreparedBridgeReinit>),
    /// The daemon answered, but it cannot be attached. Sent only when the reason changes.
    Refused(EngineError),
}

#[cfg(not(target_family = "wasm"))]
impl AutoAttach {
    fn spawn(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        interval: Duration,
        starts_player: bool,
    ) -> std::io::Result<Self> {
        let (event_tx, events) = channel();
        let (stop, stop_rx) = channel();
        let thread = std::thread::Builder::new()
            .name("voxid-auto-attach".to_string())
            .spawn(move || {
                let prepare = |is_stopped: &dyn Fn() -> bool| {
                    GuiEngineBridge::prepare_auto_attach(
                        &config_path,
                        &runtime_dir,
                        starts_player,
                        is_stopped,
                    )
                };
                try_to_attach(prepare, interval, &stop_rx, &event_tx)
            })?;
        Ok(Self {
            events,
            stop: Some(stop),
            thread,
        })
    }
}

/// Tries to attach until it succeeds or is stopped. The wait comes first, because another attempt
/// has just failed whenever this starts.
#[cfg(not(target_family = "wasm"))]
fn try_to_attach(
    prepare: impl Fn(&dyn Fn() -> bool) -> Result<PreparedBridgeReinit, HelloFailure>,
    interval: Duration,
    stop: &Receiver<()>,
    events: &Sender<AutoAttachEvent>,
) {
    let is_stopped = || matches!(stop.try_recv(), Err(TryRecvError::Disconnected));
    let mut last_refusal = None;
    while matches!(stop.recv_timeout(interval), Err(RecvTimeoutError::Timeout)) {
        match prepare(&is_stopped) {
            Ok(prepared) => {
                let _ = events.send(AutoAttachEvent::Attached(Box::new(prepared)));
                return;
            }
            Err(HelloFailure::Rejected(err)) if last_refusal.as_ref() != Some(&err) => {
                last_refusal = Some(err.clone());
                let _ = events.send(AutoAttachEvent::Refused(err));
            }
            Err(_) => {}
        }
    }
}

/// Finished reconnection: the loading operation to finish and the bridge to install.
#[cfg(not(target_family = "wasm"))]
pub(crate) struct BridgeReinitCompletion {
    pub op_id: Option<OperationId>,
    pub result: Result<PreparedBridgeReinit, ReinitFailure>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
pub(crate) struct ReinitFailure {
    pub message: String,
    /// A daemon that runs, does not answer, and is not starting. `None` also after a forced
    /// restart (root ADR 0255).
    pub remaining: Option<RemainingDaemon>,
}

#[cfg(not(target_family = "wasm"))]
impl From<String> for ReinitFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            remaining: None,
        }
    }
}

/// Change of the daemon behind a bridge that the GUI did not ask for (ADR 0174).
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DaemonChange {
    /// The daemon stopped answering, or refused the connection.
    Lost,
    /// A lost daemon is attached again.
    Returned,
    /// The connection broke and was made again before the daemon was seen as lost.
    Reconnected,
}

/// Connection target of the engine bridge, and the state shown while no bridge is connected.
pub struct BridgeLink {
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_config_path: PathBuf,
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_runtime_dir: PathBuf,
    /// Reinitialization restarts the in-process test daemon (root ADR 0226 section 11).
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    bridge_in_process_test_daemon: bool,
    bridge_reinit_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    bridge_reinit_rx:
        Option<std::sync::mpsc::Receiver<Result<PreparedBridgeReinit, ReinitFailure>>>,
    #[cfg(not(target_family = "wasm"))]
    bridge_reinit_spawner: Option<DaemonSpawnerFn>,
    disconnected_daemon_lifecycle: DaemonLifecycleState,
    daemon_log_opener_override: Option<Box<dyn DaemonLogOpener>>,
    #[cfg(not(target_family = "wasm"))]
    daemon_lost: bool,
    #[cfg(not(target_family = "wasm"))]
    daemon_reconnect_count: u64,
    #[cfg(not(target_family = "wasm"))]
    service_stopper: Box<dyn ServiceStopper>,
    #[cfg(not(target_family = "wasm"))]
    restart_controller: Arc<Mutex<dyn DaemonRestartController>>,
    #[cfg(not(target_family = "wasm"))]
    auto_attach: Option<AutoAttach>,
    /// `None` disables the automatic attempts.
    #[cfg(not(target_family = "wasm"))]
    auto_attach_interval: Option<Duration>,
    /// Text of the last failure to attach that was shown as `last_error`.
    #[cfg(not(target_family = "wasm"))]
    attach_error: Option<String>,
}

impl BridgeLink {
    /// `disconnected_lifecycle` is what the tray and the diagnosis show without a bridge.
    #[must_use]
    pub fn new(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        in_process_test_daemon: bool,
        #[cfg(not(target_family = "wasm"))] spawner: Option<DaemonSpawnerFn>,
        disconnected_lifecycle: DaemonLifecycleState,
    ) -> Self {
        Self {
            bridge_config_path: config_path,
            bridge_runtime_dir: runtime_dir,
            bridge_in_process_test_daemon: in_process_test_daemon,
            bridge_reinit_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            bridge_reinit_rx: None,
            #[cfg(not(target_family = "wasm"))]
            bridge_reinit_spawner: spawner,
            disconnected_daemon_lifecycle: disconnected_lifecycle,
            daemon_log_opener_override: None,
            #[cfg(not(target_family = "wasm"))]
            daemon_lost: false,
            #[cfg(not(target_family = "wasm"))]
            daemon_reconnect_count: 0,
            #[cfg(not(target_family = "wasm"))]
            service_stopper: Box::new(CliServiceStopper),
            #[cfg(not(target_family = "wasm"))]
            restart_controller: Arc::new(Mutex::new(CliDaemonRestartController)),
            #[cfg(not(target_family = "wasm"))]
            auto_attach: None,
            #[cfg(not(target_family = "wasm"))]
            auto_attach_interval: Some(AUTO_ATTACH_INTERVAL),
            #[cfg(not(target_family = "wasm"))]
            attach_error: None,
        }
    }

    /// Loading operation of the reconnection in progress.
    #[must_use]
    pub const fn reinit_op_id(&self) -> Option<OperationId> {
        self.bridge_reinit_op_id
    }

    /// Returns `true` when asynchronous bridge reinitialization is running (root ADR 0218).
    #[must_use]
    pub const fn is_reinit_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.bridge_reinit_op_id.is_some() || self.bridge_reinit_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.bridge_reinit_op_id.is_some()
        }
    }

    /// Daemon lifecycle to show while no bridge is connected.
    #[must_use]
    pub const fn disconnected_lifecycle(&self) -> &DaemonLifecycleState {
        &self.disconnected_daemon_lifecycle
    }

    /// Keeps an automatic attempt to attach running, and returns what its thread has reported
    /// (root ADR 0253). The caller calls [`Self::stop_auto_attach`] when none may run.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn poll_auto_attach(&mut self) -> Option<AutoAttachEvent> {
        let interval = self.auto_attach_interval?;
        // A stopped thread may still be in an attempt, and two must not overlap.
        let may_start = match &self.auto_attach {
            Some(running) if running.stop.is_some() => match running.events.try_recv() {
                Ok(AutoAttachEvent::Attached(prepared)) => {
                    self.auto_attach = None;
                    return Some(AutoAttachEvent::Attached(prepared));
                }
                Ok(refused) => return Some(refused),
                Err(TryRecvError::Empty) => false,
                Err(TryRecvError::Disconnected) => true,
            },
            Some(stopped) => stopped.thread.is_finished(),
            None => true,
        };
        if may_start {
            // Without a thread nothing is tried, and the next call starts one.
            self.auto_attach = AutoAttach::spawn(
                self.bridge_config_path.clone(),
                self.bridge_runtime_dir.clone(),
                interval,
                self.bridge_reinit_spawner.is_none() && !self.bridge_in_process_test_daemon,
            )
            .ok();
        }
        None
    }

    /// Stops the automatic attempts and drops their results, without waiting for the thread.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn stop_auto_attach(&mut self) {
        let Some(auto_attach) = &mut self.auto_attach else {
            return;
        };
        auto_attach.stop = None;
        if auto_attach.thread.is_finished() {
            self.auto_attach = None;
        } else {
            while auto_attach.events.try_recv().is_ok() {}
        }
    }

    /// Records a daemon that answered but cannot be attached, and returns `true` when that changes
    /// [`Self::disconnected_lifecycle`].
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn record_refusal(&mut self, err: &EngineError) -> bool {
        let lifecycle = super::startup_failure_lifecycle(err);
        std::mem::replace(&mut self.disconnected_daemon_lifecycle, lifecycle.clone()) != lifecycle
    }

    /// Records the failure to attach that is shown as `last_error`, if any.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn record_attach_error(&mut self, message: Option<String>) {
        self.attach_error = message;
    }

    /// Returns `true` when `message` was shown for a failure to attach.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn is_attach_error(&self, message: &str) -> bool {
        self.attach_error.as_deref() == Some(message)
    }

    /// Prepares a new bridge on a worker thread; [`Self::poll_reinit`] returns it. Replaces the
    /// automatic attempts, because this one may also start the daemon (root ADR 0253 section 2).
    /// With `force`, the daemon that does not answer is replaced first (root ADR 0255).
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn start_reinit(&mut self, op_id: OperationId, force: Option<ExpectedDaemon>) {
        self.stop_auto_attach();
        self.bridge_reinit_op_id = Some(op_id);
        let config_path = self.bridge_config_path.clone();
        let runtime_dir = self.bridge_runtime_dir.clone();
        let in_process_test_daemon = self.bridge_in_process_test_daemon;
        let spawner = self.bridge_reinit_spawner;
        let controller = Arc::clone(&self.restart_controller);
        let (tx, rx) = std::sync::mpsc::channel();
        self.bridge_reinit_rx = Some(rx);
        std::thread::spawn(move || {
            let lock_dir = runtime_dir.clone();
            if force.is_some()
                && let Err(err) =
                    run_restart_controller(&*controller, &config_path, &runtime_dir, force)
            {
                let _ = tx.send(Err(err.into_message().into()));
                return;
            }
            let res = if in_process_test_daemon {
                GuiEngineBridge::prepare_for_test(config_path, runtime_dir)
            } else {
                GuiEngineBridge::prepare_reinit(
                    config_path,
                    runtime_dir,
                    DAEMON_AUTOSTART_TIMEOUT,
                    spawner,
                )
            };
            let _ = tx.send(res.map_err(|err| {
                match err {
                    EngineError::AlreadyRunning
                        if voxid::engine::starting_daemon_pid(&lock_dir).is_some() =>
                    {
                        crate::degraded::DAEMON_STARTING_EXPLANATION
                            .to_string()
                            .into()
                    }
                    err => ReinitFailure {
                        message: err.to_string(),
                        remaining: (err == EngineError::AlreadyRunning && force.is_none())
                            .then(|| find_daemon(&lock_dir))
                            .flatten(),
                    },
                }
            }));
        });
    }

    /// Returns the finished reconnection once, after recording its outcome in
    /// [`Self::disconnected_lifecycle`].
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn poll_reinit(&mut self) -> Option<BridgeReinitCompletion> {
        let result = match self.bridge_reinit_rx.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(
                "Audio engine bridge reinitialization worker disconnected unexpectedly."
                    .to_string()
                    .into(),
            ),
        };
        self.bridge_reinit_rx = None;
        self.record_reinit_outcome(result.as_ref().err().map(|err| err.message.as_str()));
        Some(BridgeReinitCompletion {
            op_id: self.bridge_reinit_op_id.take(),
            result,
        })
    }

    /// Records a finished reconnection, with its error if it failed.
    pub(crate) fn record_reinit_outcome(&mut self, error: Option<&str>) {
        self.disconnected_daemon_lifecycle =
            error.map_or(DaemonLifecycleState::Disconnected, |message| {
                DaemonLifecycleState::Error {
                    message: message.to_string(),
                }
            });
    }

    /// Compares the daemon behind the bridge with the one seen last. A restart that the GUI asked
    /// for is no change until it ends, and silence is none until the daemon answers or is lost
    /// (root ADR 0243).
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn observe_daemon(
        &mut self,
        lifecycle: &DaemonLifecycleState,
        reconnect_count: u64,
    ) -> Option<DaemonChange> {
        if matches!(
            lifecycle,
            DaemonLifecycleState::Restarting
                | DaemonLifecycleState::NotResponding { .. }
                | DaemonLifecycleState::Starting { .. }
        ) {
            return None;
        }
        let was_lost = std::mem::replace(&mut self.daemon_lost, !lifecycle.is_connected());
        let reconnected =
            std::mem::replace(&mut self.daemon_reconnect_count, reconnect_count) != reconnect_count;
        match (was_lost, self.daemon_lost) {
            (false, true) => Some(DaemonChange::Lost),
            (true, false) => Some(DaemonChange::Returned),
            (false, false) if reconnected => Some(DaemonChange::Reconnected),
            _ => None,
        }
    }

    /// Opens the daemon log without a bridge (ADR 0182).
    pub fn open_logs(&mut self, paths: &voxid::diagnostics::DaemonLogPaths) -> Result<(), String> {
        match &mut self.daemon_log_opener_override {
            Some(opener) => opener.open_logs(paths),
            None => OsDaemonLogOpener.open_logs(paths),
        }
    }

    /// Replaces the opener used by [`Self::open_logs`].
    pub fn set_log_opener_for_test(&mut self, opener: Box<dyn DaemonLogOpener>) {
        self.daemon_log_opener_override = Some(opener);
    }

    /// Stops the daemon together with its OS service (root ADR 0242). Returns `false` when the
    /// service does not run this daemon or could not be stopped, so the daemon still has to be
    /// asked to shut down.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn stop_service(&self) -> bool {
        let runtime_dir = &self.bridge_runtime_dir;
        self.service_stopper.owns(runtime_dir)
            && self
                .service_stopper
                .stop(&self.bridge_config_path, runtime_dir)
                .is_ok()
    }

    /// The daemon that holds the lock. Takes a free lock for a moment.
    pub(crate) fn running_daemon(&self) -> Option<RemainingDaemon> {
        #[cfg(not(target_family = "wasm"))]
        {
            find_daemon(&self.bridge_runtime_dir)
        }
        #[cfg(target_family = "wasm")]
        {
            None
        }
    }

    /// Replaces the restart that a forced reconnection runs first.
    #[cfg(not(target_family = "wasm"))]
    pub fn set_restart_controller_for_test(&mut self, controller: impl DaemonRestartController) {
        self.restart_controller = Arc::new(Mutex::new(controller));
    }

    /// Replaces the stopper used by `Stop Engine & Quit`.
    #[cfg(not(target_family = "wasm"))]
    pub fn set_service_stopper_for_test(&mut self, stopper: Box<dyn ServiceStopper>) {
        self.service_stopper = stopper;
    }

    /// Changes the wait before each automatic attempt that starts from now on.
    #[cfg(not(target_family = "wasm"))]
    pub fn set_auto_attach_interval_for_test(&mut self, interval: Duration) {
        self.auto_attach_interval = Some(interval);
    }

    /// Ends the automatic attempts for good.
    #[cfg(not(target_family = "wasm"))]
    pub fn disable_auto_attach_for_test(&mut self) {
        self.stop_auto_attach();
        self.auto_attach_interval = None;
    }

    /// Marks a reconnection as running, or not, without a worker thread.
    pub fn set_reinit_op_id_for_test(&mut self, op_id: Option<OperationId>) {
        self.bridge_reinit_op_id = op_id;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    fn link() -> BridgeLink {
        BridgeLink::new(
            PathBuf::new(),
            PathBuf::new(),
            true,
            None,
            DaemonLifecycleState::Stopped,
        )
    }

    #[test]
    fn adr0242_i5_shutdown_is_still_needed_unless_the_service_stopped() {
        struct Stopper {
            owns: bool,
            result: Result<(), String>,
        }
        impl ServiceStopper for Stopper {
            fn owns(&self, _: &std::path::Path) -> bool {
                self.owns
            }
            fn stop(&self, _: &std::path::Path, _: &std::path::Path) -> Result<(), String> {
                assert!(self.owns, "never stops the service of another daemon");
                self.result.clone()
            }
        }

        let mut link = link();
        for (owns, result, stopped) in [
            (true, Ok(()), true),
            (true, Err("launchctl failed".to_string()), false),
            (false, Ok(()), false),
        ] {
            link.set_service_stopper_for_test(Box::new(Stopper { owns, result }));
            assert_eq!(link.stop_service(), stopped);
        }
    }

    #[test]
    fn adr0240_a4_failed_reinit_is_reported_once() {
        let mut link = link();
        assert!(!link.is_reinit_in_progress());
        assert!(link.poll_reinit().is_none());

        let (tx, rx) = channel();
        link.bridge_reinit_op_id = Some(7);
        link.bridge_reinit_rx = Some(rx);
        assert!(link.is_reinit_in_progress());
        assert!(link.poll_reinit().is_none(), "still running");
        assert_eq!(
            *link.disconnected_lifecycle(),
            DaemonLifecycleState::Stopped
        );

        tx.send(Err("refused".to_string().into())).unwrap();
        let done = link.poll_reinit().unwrap();
        assert_eq!(done.op_id, Some(7));
        assert_eq!(done.result.err().unwrap().message, "refused");
        assert_eq!(
            *link.disconnected_lifecycle(),
            DaemonLifecycleState::Error {
                message: "refused".to_string()
            }
        );
        assert!(!link.is_reinit_in_progress() && link.poll_reinit().is_none());
    }

    #[test]
    fn adr0240_a4_lost_reinit_worker_is_a_failure() {
        let mut link = link();
        let (tx, rx) = channel();
        link.bridge_reinit_rx = Some(rx);
        drop(tx);
        let error = link.poll_reinit().unwrap().result.err().unwrap().message;
        assert!(error.contains("disconnected unexpectedly"), "{error}");
        assert!(!link.is_reinit_in_progress());
    }

    #[test]
    fn adr0174_observe_daemon_reports_each_change_once() {
        let running = DaemonLifecycleState::Running { pid: Some(1) };
        let lost = DaemonLifecycleState::Disconnected;
        let error = DaemonLifecycleState::Error {
            message: "refused".to_string(),
        };
        let silent = DaemonLifecycleState::NotResponding { pid: Some(1) };
        let starting = DaemonLifecycleState::Starting { pid: Some(1) };
        let mut link = link();
        for (lifecycle, reconnects, expected) in [
            (&running, 0, None),
            (&running, 0, None),
            (&running, 1, Some(DaemonChange::Reconnected)),
            (&running, 1, None),
            (&silent, 2, None),
            (&starting, 2, None),
            (&lost, 1, Some(DaemonChange::Lost)),
            (&error, 1, None),
            (&DaemonLifecycleState::Restarting, 1, None),
            (&running, 2, Some(DaemonChange::Returned)),
            (&running, 2, None),
            (&DaemonLifecycleState::Restarting, 2, None),
            (&error, 2, Some(DaemonChange::Lost)),
        ] {
            assert_eq!(
                link.observe_daemon(lifecycle, reconnects),
                expected,
                "{lifecycle:?} {reconnects:?}"
            );
        }
    }

    #[test]
    fn adr0240_a4_successful_reinit_clears_the_error() {
        let mut link = link();
        link.record_reinit_outcome(Some("refused"));
        link.record_reinit_outcome(None);
        assert_eq!(
            *link.disconnected_lifecycle(),
            DaemonLifecycleState::Disconnected
        );
    }
}
