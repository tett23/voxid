//! Where the engine bridge connects to, and the progress of a reconnection (root ADR 0240).

use std::path::PathBuf;

use voxid::ui_state::OperationId;

#[cfg(not(target_family = "wasm"))]
use crate::bridge::{
    DAEMON_AUTOSTART_TIMEOUT, DaemonSpawnerFn, GuiEngineBridge, PreparedBridgeReinit,
};
use crate::bridge::{DaemonLogOpener, OsDaemonLogOpener};
use crate::tray::DaemonLifecycleState;

/// Finished reconnection: the loading operation to finish and the bridge to install.
#[cfg(not(target_family = "wasm"))]
pub(crate) struct BridgeReinitCompletion {
    pub op_id: Option<OperationId>,
    pub result: Result<PreparedBridgeReinit, String>,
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
    bridge_reinit_rx: Option<std::sync::mpsc::Receiver<Result<PreparedBridgeReinit, String>>>,
    #[cfg(not(target_family = "wasm"))]
    bridge_reinit_spawner: Option<DaemonSpawnerFn>,
    disconnected_daemon_lifecycle: DaemonLifecycleState,
    daemon_log_opener_override: Option<Box<dyn DaemonLogOpener>>,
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

    /// Prepares a new bridge on a worker thread; [`Self::poll_reinit`] returns it.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn start_reinit(&mut self, op_id: OperationId) {
        self.bridge_reinit_op_id = Some(op_id);
        let config_path = self.bridge_config_path.clone();
        let runtime_dir = self.bridge_runtime_dir.clone();
        let in_process_test_daemon = self.bridge_in_process_test_daemon;
        let spawner = self.bridge_reinit_spawner;
        let (tx, rx) = std::sync::mpsc::channel();
        self.bridge_reinit_rx = Some(rx);
        std::thread::spawn(move || {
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
            let _ = tx.send(res.map_err(|e| e.to_string()));
        });
    }

    /// Returns the finished reconnection once, after recording its outcome in
    /// [`Self::disconnected_lifecycle`].
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn poll_reinit(&mut self) -> Option<BridgeReinitCompletion> {
        use std::sync::mpsc::TryRecvError;

        let result = match self.bridge_reinit_rx.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(
                "Audio engine bridge reinitialization worker disconnected unexpectedly."
                    .to_string(),
            ),
        };
        self.bridge_reinit_rx = None;
        self.record_reinit_outcome(result.as_ref().err().map(String::as_str));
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

        tx.send(Err("refused".to_string())).unwrap();
        let done = link.poll_reinit().unwrap();
        assert_eq!(done.op_id, Some(7));
        assert_eq!(done.result.err().as_deref(), Some("refused"));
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
        let error = link.poll_reinit().unwrap().result.err().unwrap();
        assert!(error.contains("disconnected unexpectedly"), "{error}");
        assert!(!link.is_reinit_in_progress());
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
