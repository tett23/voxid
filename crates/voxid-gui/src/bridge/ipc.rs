//! `ipc` submodule of `GuiEngineBridge` (root ADR 0178).

#[cfg(not(target_family = "wasm"))]
use super::daemon_poll::PollKind;
use super::*;
use crate::tray::RemainingDaemon;
use voxid::daemon::ExpectedDaemon;

/// Ensures Windows child processes never spawn a console window (`CREATE_NO_WINDOW`).
#[cfg(not(target_family = "wasm"))]
pub(super) fn apply_windows_no_window(cmd: &mut std::process::Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

/// Metadata collected from a freshly restarted resident daemon's `Hello` handshake (ADR 0174).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonReconnectInfo {
    pub pid: Option<u32>,
    pub telemetry_shm_name: Option<String>,
    pub config_revision: u64,
}

/// Terminal outcome of a non-blocking daemon restart attempt (ADR 0174).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonRestartOutcome {
    Restarted(DaemonReconnectInfo),
    ProtocolMismatch {
        expected: u32,
        actual: u32,
        message: String,
    },
    /// The daemon did not exit when asked, so only a forced restart replaces it (root ADR 0255).
    StillRunning {
        daemon: RemainingDaemon,
        message: String,
    },
    Failed {
        message: String,
    },
}

/// Why `voxid daemon restart` failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonRestartError {
    /// The CLI ended with the exit code 75 (root ADR 0255).
    StillRunning {
        message: String,
    },
    Other {
        message: String,
    },
}

impl From<String> for DaemonRestartError {
    fn from(message: String) -> Self {
        Self::Other { message }
    }
}

impl DaemonRestartError {
    #[must_use]
    pub fn into_message(self) -> String {
        match self {
            Self::StillRunning { message } | Self::Other { message } => message,
        }
    }
}

/// Abstract daemon restart runner so non-blocking lifecycle transitions can be
/// tested deterministically without invoking real OS service managers (ADR 0174).
pub trait DaemonRestartController: Send + 'static {
    /// `force` is the daemon to end if it does not exit when asked. Another one is left alone
    /// (root ADR 0255).
    fn restart_and_wait(
        &self,
        config_path: &Path,
        runtime_dir: &Path,
        force: Option<ExpectedDaemon>,
    ) -> Result<(), DaemonRestartError>;
}

/// Default [`DaemonRestartController`] that invokes `voxid --config <path> daemon restart` (ADR 0174).
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Default)]
pub struct CliDaemonRestartController;

/// File name of the `voxid` CLI next to `voxid-gui` (`voxid.exe` on Windows).
#[cfg(not(target_family = "wasm"))]
const VOXID_CLI_FILE_NAME: &str = if cfg!(windows) { "voxid.exe" } else { "voxid" };

#[cfg(not(target_family = "wasm"))]
pub(super) fn voxid_cli_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
        if let Some(dir) = resolved.parent() {
            candidates.push(dir.join(VOXID_CLI_FILE_NAME));
        }
    }
    candidates.push(PathBuf::from(VOXID_CLI_FILE_NAME));
    candidates
}

/// Arguments of the daemon restart. The CLI alone decides whether `config.toml` is missing, so
/// the flag is always passed (root ADR 0244).
#[cfg(not(target_family = "wasm"))]
pub(super) fn daemon_restart_args(
    config_path: &Path,
    force: Option<ExpectedDaemon>,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "--config".into(),
        config_path.as_os_str().to_owned(),
        "daemon".into(),
        "restart".into(),
        "--allow-missing-config".into(),
    ];
    if let Some(expected) = force {
        args.push("--force".into());
        args.push("--expect-daemon".into());
        args.push(expected.to_string().into());
    }
    args
}

#[cfg(not(target_family = "wasm"))]
impl DaemonRestartController for CliDaemonRestartController {
    fn restart_and_wait(
        &self,
        config_path: &Path,
        runtime_dir: &Path,
        force: Option<ExpectedDaemon>,
    ) -> Result<(), DaemonRestartError> {
        let candidates = voxid_cli_candidates();
        let mut last_err = String::from("voxid binary not found");
        for bin in candidates {
            let mut cmd = std::process::Command::new(&bin);
            apply_windows_no_window(&mut cmd);
            let output = cmd
                .env("VOXID_RUNTIME_DIR", runtime_dir)
                .args(daemon_restart_args(config_path, force))
                .output();
            match output {
                Ok(out) if out.status.success() => return Ok(()),
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let message = if stderr.is_empty() {
                        format!("exit status {}", out.status)
                    } else {
                        stderr
                    };
                    let is_still_running =
                        out.status.code() == Some(i32::from(voxid::driver::EXIT_TEMPFAIL));
                    return Err(if is_still_running {
                        DaemonRestartError::StillRunning { message }
                    } else {
                        message.into()
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    last_err = format!("{}: {err}", bin.display());
                }
                Err(err) => {
                    return Err(DaemonRestartError::from(format!(
                        "failed to execute {}: {err}",
                        bin.display()
                    )));
                }
            }
        }
        Err(last_err.into())
    }
}

#[cfg(not(target_family = "wasm"))]
pub(super) struct DaemonRestartCompletion {
    outcome: DaemonRestartOutcome,
    client: Option<PersistentIpcClient>,
    config: Option<VoxidConfig>,
    status: Option<AudioEngineStatus>,
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn read_daemon_lock_pid(runtime_dir: &Path) -> Option<u32> {
    std::fs::read_to_string(voxid::engine::lock_file_path(runtime_dir))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
}

/// The daemon that holds the lock. Takes a free lock for a moment.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn find_daemon(runtime_dir: &Path) -> Option<RemainingDaemon> {
    let holder = voxid::engine::LockHolder::find(runtime_dir)?;
    Some(RemainingDaemon {
        pid: holder.pid,
        identity: holder.identity,
    })
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn run_restart_controller(
    controller: &std::sync::Mutex<dyn DaemonRestartController>,
    config_path: &Path,
    runtime_dir: &Path,
    force: Option<ExpectedDaemon>,
) -> Result<(), DaemonRestartError> {
    match controller.lock() {
        Ok(guard) => guard.restart_and_wait(config_path, runtime_dir, force),
        Err(_) => Err("daemon restart controller lock poisoned".to_string().into()),
    }
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn run_daemon_restart_worker(
    controller: &std::sync::Mutex<dyn DaemonRestartController>,
    config_path: &Path,
    runtime_dir: &Path,
    endpoint: &IpcEndpoint,
    force: Option<ExpectedDaemon>,
) -> DaemonRestartCompletion {
    if let Err(err) = run_restart_controller(controller, config_path, runtime_dir, force) {
        let outcome = match err {
            // To offer what has just failed again would not help. Neither would it to end a daemon
            // that has exited since.
            DaemonRestartError::StillRunning { message } if force.is_none() => {
                match find_daemon(runtime_dir) {
                    Some(daemon) => DaemonRestartOutcome::StillRunning { daemon, message },
                    None => DaemonRestartOutcome::Failed { message },
                }
            }
            err => DaemonRestartOutcome::Failed {
                message: err.into_message(),
            },
        };
        return DaemonRestartCompletion {
            outcome,
            client: None,
            config: None,
            status: None,
        };
    }

    let mut client = PersistentIpcClient::new(endpoint);
    let (telemetry_shm_name, hello_revision) = match client.connect_and_hello() {
        Ok(IpcResponse::Hello {
            protocol_version,
            telemetry_shm_name,
            config_revision,
            ..
        }) => {
            if protocol_version != voxid::engine::IPC_PROTOCOL_VERSION {
                return DaemonRestartCompletion {
                    outcome: DaemonRestartOutcome::ProtocolMismatch {
                        expected: voxid::engine::IPC_PROTOCOL_VERSION,
                        actual: protocol_version,
                        message: format!(
                            "IPC protocol mismatch: client={}, daemon={protocol_version}",
                            voxid::engine::IPC_PROTOCOL_VERSION
                        ),
                    },
                    client: None,
                    config: None,
                    status: None,
                };
            }
            (telemetry_shm_name, config_revision)
        }
        Err(EngineError::ProtocolMismatch {
            expected,
            actual,
            message,
        }) => {
            return DaemonRestartCompletion {
                outcome: DaemonRestartOutcome::ProtocolMismatch {
                    expected,
                    actual,
                    message,
                },
                client: None,
                config: None,
                status: None,
            };
        }
        Err(err) => {
            return DaemonRestartCompletion {
                outcome: DaemonRestartOutcome::Failed {
                    message: err.to_string(),
                },
                client: None,
                config: None,
                status: None,
            };
        }
        Ok(_) => {
            return DaemonRestartCompletion {
                outcome: DaemonRestartOutcome::Failed {
                    message: "unexpected IPC response to Hello handshake after restart".to_string(),
                },
                client: None,
                config: None,
                status: None,
            };
        }
    };

    let config = match client.send(&IpcRequest::GetConfig) {
        Ok(IpcResponse::Config(remote)) => Some(remote.normalized()),
        _ => None,
    };
    let status = match client.send(&IpcRequest::Status) {
        Ok(IpcResponse::Status(st)) => Some(st),
        _ => None,
    };
    let config_revision = status
        .as_ref()
        .map_or(hello_revision, |st| st.config_revision);
    let pid = read_daemon_lock_pid(runtime_dir);

    DaemonRestartCompletion {
        outcome: DaemonRestartOutcome::Restarted(DaemonReconnectInfo {
            pid,
            telemetry_shm_name,
            config_revision,
        }),
        client: Some(client),
        config,
        status,
    }
}

impl GuiEngineBridge {
    /// Resolves daemon log paths using `self.config.logging` and delegates to `self.log_opener` (ADR 0182).
    pub fn open_daemon_logs(&mut self) -> Result<(), String> {
        let paths = voxid::diagnostics::default_daemon_log_paths(Some(&self.config.logging))
            .ok_or_else(|| {
                "could not resolve daemon log directory (VOXID_LOG_DIR / HOME / XDG_STATE_HOME / LOCALAPPDATA unset)".to_string()
            })?;
        self.log_opener.open_logs(&paths)
    }

    /// Returns `(epoch, last_seq)` of the attached telemetry cursor (ADR 0174).
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn attached_telemetry_cursor(&self) -> (u64, u64) {
        if let Some(reader) = &self.telemetry_reader {
            (reader.last_epoch(), reader.last_seq())
        } else {
            (self.attached_telemetry_epoch, self.attached_telemetry_seq)
        }
    }

    /// Returns `(recording_active, recording_elapsed_ms)` using a live `IpcRequest::Status`
    /// probe in `AttachedClient` mode (falling back to `cached` if unreachable), or the
    /// in-process runtime status otherwise (ADR 0174, ADR 0175).
    #[must_use]
    pub fn is_recording_active_for_quit(&self, cached: &AudioEngineStatus) -> (bool, u64) {
        if let Some(rt) = &self.runtime {
            let st = rt.status();
            return (st.recording_active, st.recording_elapsed_ms);
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient
            && self.daemon_lifecycle_state.is_connected()
            && let Ok(IpcResponse::Status(st)) = self.send_attached_request(&IpcRequest::Status)
        {
            return (st.recording_active, st.recording_elapsed_ms);
        }
        (cached.recording_active, cached.recording_elapsed_ms)
    }

    /// Returns whether `path` is the file being recorded now, using the in-process runtime
    /// or a live daemon probe (falling back to `cached` if unreachable) (root ADR 0233).
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn is_active_recording_file(
        &self,
        cached: &AudioEngineStatus,
        path: &std::path::Path,
    ) -> bool {
        let live = if let Some(rt) = &self.runtime {
            Some(rt.status())
        } else if self.mode == RuntimeMode::AttachedClient
            && self.daemon_lifecycle_state.is_connected()
            && let Ok(IpcResponse::Status(status)) = self.send_attached_request(&IpcRequest::Status)
        {
            Some(status)
        } else {
            None
        };
        voxid::recording::is_active_recording_file(live.as_ref().unwrap_or(cached), path)
    }

    /// Follows the daemon while the window is hidden, without draining waveform buckets (ADR 0185).
    /// Returns the newest [`AudioEngineStatus`] when it has arrived.
    ///
    /// Asks for `Status` and `IoDiagnostics` when `due`; `VoxidApp::poll_tray_backend` keeps the
    /// interval of 1000 ms.
    pub fn refresh_tray_status_lightweight(&mut self, due: bool) -> Option<AudioEngineStatus> {
        #[cfg(target_family = "wasm")]
        {
            let _ = due;
            None
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let answer = self.exchange(PollKind::Status, due, || IpcRequest::Status);
            self.poll_io_diagnostics(due);
            let Some(Ok(IpcResponse::Status(status))) = answer else {
                return None;
            };
            self.observe_ipc_answer(&status);
            self.daemon_lifecycle_state.is_connected().then_some(status)
        }
    }

    /// Opens the telemetry of the daemon, or polls it over IPC when it cannot be opened
    /// (ADR 0174). With `same_process`, an unchanged segment keeps its reader and its position, so
    /// that the waveforms are not drawn twice.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn open_telemetry(&mut self, spec: Option<&str>, same_process: bool) {
        let reader = spec.and_then(|s| voxid::engine::TelemetryShmReader::open_from_spec(s).ok());
        self.attached_telemetry_poll_enabled = reader.is_none();
        self.last_telemetry_poll_at = None;
        // It would continue from the position of the previous daemon.
        self.poll.forget(PollKind::Telemetry);
        match (&self.telemetry_reader, reader) {
            (Some(current), Some(next))
                if same_process && current.last_epoch() == next.last_epoch() => {}
            (_, next) => {
                self.attached_telemetry_epoch = next
                    .as_ref()
                    .map_or(0, voxid::engine::TelemetryShmReader::last_epoch);
                self.attached_telemetry_seq = 0;
                self.telemetry_reader = next;
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn remember_status(&self, status: AudioEngineStatus) {
        if let Ok(mut guard) = self.last_attached_status.lock() {
            *guard = Some(status);
        }
    }

    /// Returns the last `Status` answer of the attached daemon.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn last_attached_status(&self) -> Option<AudioEngineStatus> {
        self.last_attached_status.lock().ok()?.clone()
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn observe_ipc_error(&mut self, err: &EngineError) {
        if self.mode != RuntimeMode::AttachedClient
            || matches!(
                self.daemon_lifecycle_state,
                crate::tray::DaemonLifecycleState::Restarting
            )
        {
            return;
        }
        match err {
            EngineError::NotRunning => {
                self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Disconnected;
            }
            EngineError::ProtocolMismatch { message, .. } => {
                self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error {
                    message: message.clone(),
                };
            }
            _ => {}
        }
    }

    /// Begins a non-blocking daemon restart in `AttachedClient` mode (ADR 0174).
    ///
    /// Flushes any pending `config.toml` save, closes the old `PersistentIpcClient`,
    /// resets telemetry reader state, transitions to `Restarting`, and runs the
    /// [`DaemonRestartController`] plus `Hello` / `GetConfig` / `Status` reconnect
    /// probe on a background thread.
    ///
    /// Returns `Ok(true)` if a restart was started, or `Ok(false)` if not in
    /// `AttachedClient` mode or if a restart is already in progress.
    pub fn begin_daemon_restart(&mut self) -> Result<bool, EngineError> {
        self.begin_daemon_restart_with(None)
    }

    /// Same as [`Self::begin_daemon_restart`]. `force` is the daemon to end if it does not
    /// exit when asked, so only the confirmation of the user may set it (root ADR 0255).
    pub(crate) fn begin_daemon_restart_with(
        &mut self,
        force: Option<ExpectedDaemon>,
    ) -> Result<bool, EngineError> {
        #[cfg(target_family = "wasm")]
        {
            let _ = force;
            Ok(false)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            if self.mode != RuntimeMode::AttachedClient
                || matches!(
                    self.daemon_lifecycle_state,
                    crate::tray::DaemonLifecycleState::Restarting
                )
            {
                return Ok(false);
            }
            if self.is_background_commit_pending() {
                self.save_and_set_aside_background_commit()?;
            } else {
                self.flush_pending_save()?;
            }
            // The new daemon has other diagnostics.
            self.loading_over = None;
            self.poll.stop();
            self.poll.reattach_base = self.config.clone();
            if let Some(ref client) = self.attached_ipc_client
                && let Ok(mut guard) = client.lock()
            {
                guard.close();
            }
            self.telemetry_reader = None;
            self.attached_telemetry_epoch = 0;
            self.attached_telemetry_seq = 0;
            self.attached_telemetry_poll_enabled = false;
            self.last_telemetry_poll_at = None;
            self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Restarting;

            let controller = Arc::clone(&self.daemon_restart_controller);
            let config_path = self.config_path.clone();
            let endpoint = self.endpoint.clone();
            let runtime_dir = self.runtime_dir.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.daemon_restart_rx = Some(rx);

            std::thread::Builder::new()
                .name("voxid-daemon-restart".to_string())
                .spawn(move || {
                    let completion = run_daemon_restart_worker(
                        &*controller,
                        &config_path,
                        &runtime_dir,
                        &endpoint,
                        force,
                    );
                    let _ = tx.send(completion);
                })
                .map_err(|err| {
                    self.daemon_restart_rx = None;
                    self.fail_restart(format!("failed to spawn restart worker: {err}"));
                    EngineError::Ipc(err.to_string())
                })?;
            Ok(true)
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn fail_restart(&mut self, message: String) {
        self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error { message };
        // The old daemon may go on.
        self.resume_background_commit();
    }

    /// Polls for completion of an in-flight daemon restart without blocking (ADR 0174).
    ///
    /// On success, replaces `attached_ipc_client`, re-opens `TelemetryShmReader`
    /// (resetting `last_seq` to `0` and tracking the new `epoch`), or enables
    /// `PollTelemetry` fallback if SHM cannot be opened, syncs `config` /
    /// `config_revision`, and transitions to `DaemonLifecycleState::Running`. Edits made
    /// during the restart stay in `config` and go to the daemon (root ADR 0241).
    /// On `protocol_mismatch` or failure, transitions to `DaemonLifecycleState::Error`
    /// without falling back to an in-process engine (root ADR 0226).
    pub fn poll_daemon_restart(
        &mut self,
    ) -> Option<(DaemonRestartOutcome, Option<AudioEngineStatus>)> {
        #[cfg(target_family = "wasm")]
        {
            None
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let rx = self.daemon_restart_rx.as_ref()?;
            let completion = match rx.try_recv() {
                Ok(c) => c,
                Err(std::sync::mpsc::TryRecvError::Empty) => return None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.daemon_restart_rx = None;
                    let message = "daemon restart worker exited unexpectedly".to_string();
                    self.fail_restart(message.clone());
                    return Some((DaemonRestartOutcome::Failed { message }, None));
                }
            };
            self.daemon_restart_rx = None;
            match &completion.outcome {
                DaemonRestartOutcome::Restarted(info) => {
                    // The new daemon has read the file, and nothing of the old one goes on.
                    self.set_aside = None;
                    self.unsettled = None;
                    if let Some(client) = completion.client {
                        self.attached_ipc_client = Some(std::sync::Mutex::new(client));
                    }
                    self.open_telemetry(info.telemetry_shm_name.as_deref(), false);
                    self.config_revision = completion
                        .status
                        .as_ref()
                        .map_or(info.config_revision, |st| st.config_revision);
                    self.daemon_lifecycle_state =
                        crate::tray::DaemonLifecycleState::Running { pid: info.pid };
                    if let Ok(mut guard) = self.last_attached_status.lock() {
                        *guard = completion.status.clone();
                    }
                    if let Some(cfg) = completion.config {
                        self.take_in_restarted_daemon(cfg.normalized());
                    }
                    let _ = self.refresh_io_diagnostics();
                }
                DaemonRestartOutcome::ProtocolMismatch { message, .. }
                | DaemonRestartOutcome::StillRunning { message, .. }
                | DaemonRestartOutcome::Failed { message } => {
                    self.fail_restart(message.clone());
                }
            }
            Some((completion.outcome, completion.status))
        }
    }

    /// Polls the device-switch, I/O stall, OBS event, and preview sources on the bridge.
    ///
    /// IPC requests are handled only by `voxid::host` in the daemon (root ADR 0226).
    #[cfg(not(target_family = "wasm"))]
    pub fn poll_ipc(&mut self) {
        self.receive_daemon_answers_now();
        self.poll_monitor_device_switch();
        self.poll_io_stall_recovery();
        self.poll_obs_events();
        self.poll_preview(Instant::now());
        if let Some(runtime) = &mut self.runtime {
            runtime.sync_virtual_toggles(Instant::now());
        }
    }

    /// Sends `req` to the attached daemon over the persistent IPC client (root ADR 0226).
    /// Refused while the daemon does not respond (root ADR 0243) or audio files are loading
    /// (root ADR 0263).
    ///
    /// Integration tests use this instead of handling requests in the GUI process;
    /// a transport failure comes back as `IpcResponse::Error { code: "ipc_error" }`.
    #[cfg(not(target_family = "wasm"))]
    pub fn send_ipc_request_for_test(&self, req: IpcRequest) -> IpcResponse {
        self.send_attached_request(&req)
            .unwrap_or_else(|err| IpcResponse::Error {
                code: "ipc_error".to_string(),
                message: err.to_string(),
            })
    }

    /// Pushes an externally received [`WaveformBucket`] into the attached client ring.
    #[cfg(not(target_family = "wasm"))]
    pub fn push_attached_waveform_bucket(&mut self, bucket: WaveformBucket) -> bool {
        self.attached_wf_tx
            .as_mut()
            .is_some_and(|tx| tx.try_push(bucket))
    }

    /// Returns the last observed configuration revision counter (ADR 0162).
    #[must_use]
    pub fn config_revision(&self) -> u64 {
        self.runtime
            .as_ref()
            .map_or(self.config_revision, AudioEngineRuntime::config_revision)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn send_attached_request(
        &self,
        req: &IpcRequest,
    ) -> Result<IpcResponse, EngineError> {
        #[cfg(test)]
        self.attached_request_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.ensure_daemon_responds()?;
        self.ensure_not_loading()?;
        let result = if let Some(ref client) = self.attached_ipc_client {
            client
                .lock()
                .map_err(|_| EngineError::Ipc("attached IPC client lock poisoned".to_string()))?
                .send(req)
        } else {
            send_ipc_request(&self.endpoint, req)
        };
        match &result {
            Ok(answer) => {
                self.poll.record_operation(req, answer);
                if let IpcResponse::Status(status) = answer {
                    self.remember_status(status.clone());
                }
            }
            Err(err) => self.poll.record_failure(err),
        }
        result
    }

    #[cfg(all(test, not(target_family = "wasm")))]
    pub(crate) fn attached_request_count(&self) -> usize {
        self.attached_request_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(all(test, not(target_family = "wasm")))]
    pub(crate) fn reset_attached_request_count(&self) {
        self.attached_request_count
            .store(0, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn build_live_commit_payload(
        committed: &VoxidConfig,
        desired: &VoxidConfig,
        expected_revision: u64,
        commands: &[EngineCommand],
        input_driver_toggles: &[(usize, bool)],
        output_driver_toggles: &[(usize, bool)],
    ) -> Option<voxid::engine::LiveCommitPayload> {
        if commands.len() > voxid::engine::MAX_LIVE_COMMANDS
            || input_driver_toggles.len() > voxid::engine::MAX_DRIVER_TOGGLES
            || output_driver_toggles.len() > voxid::engine::MAX_DRIVER_TOGGLES
        {
            return None;
        }
        if !commands.iter().all(voxid::engine::is_live_commit_encodable) {
            return None;
        }
        // `SetBusMute` only encodes `!enabled || mute`; fall back to full config when
        // an output's mute flag changes while disabled so the daemon config stays exact.
        for (c_out, d_out) in committed.outputs.iter().zip(desired.outputs.iter()) {
            if !d_out.enabled && c_out.mute != d_out.mute {
                return None;
            }
        }
        let mut in_toggles = Vec::with_capacity(input_driver_toggles.len());
        for &(idx, enabled) in input_driver_toggles {
            in_toggles.push((u32::try_from(idx).ok()?, enabled));
        }
        let mut out_toggles = Vec::with_capacity(output_driver_toggles.len());
        for &(idx, enabled) in output_driver_toggles {
            out_toggles.push((u32::try_from(idx).ok()?, enabled));
        }
        Some(voxid::engine::LiveCommitPayload {
            expected_revision,
            commands: commands.to_vec(),
            input_driver_toggles: in_toggles,
            output_driver_toggles: out_toggles,
        })
    }

    /// Commits `norm` to the attached daemon in full. The daemon may rebuild its I/O for
    /// the change, so the driver warnings are read back for `take_warnings` (ADR 0111,
    /// root ADR 0226).
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn send_full_config_commit(&mut self, norm: VoxidConfig) -> Result<(), EngineError> {
        match self.send_attached_request(&IpcRequest::CommitConfig {
            config: Box::new(norm.clone()),
        })? {
            IpcResponse::Config(committed) => {
                self.config = committed;
                if let Ok(IpcResponse::Status(st)) = self.send_attached_request(&IpcRequest::Status)
                {
                    self.config_revision = st.config_revision;
                }
                self.mark_dirty();
                let _ = self.refresh_io_diagnostics();
                Ok(())
            }
            IpcResponse::Ok => {
                self.config = norm;
                self.mark_dirty();
                let _ = self.refresh_io_diagnostics();
                Ok(())
            }
            IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
            _ => {
                self.config = norm;
                Ok(())
            }
        }
    }

    /// Reads the configuration of the attached daemon and its revision.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn fetch_daemon_config(&self) -> Result<(VoxidConfig, u64), EngineError> {
        let remote = match self.send_attached_request(&IpcRequest::GetConfig)? {
            IpcResponse::Config(cfg) => cfg.normalized(),
            IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
            _ => {
                return Err(EngineError::Ipc(
                    "unexpected response to GetConfig while reading the daemon configuration"
                        .to_string(),
                ));
            }
        };
        let status_rev = match self.send_attached_request(&IpcRequest::Status)? {
            IpcResponse::Status(st) => st.config_revision,
            IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
            _ => {
                return Err(EngineError::Ipc(
                    "unexpected response to Status while reading the daemon configuration"
                        .to_string(),
                ));
            }
        };
        Ok((remote, status_rev))
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn retry_commit(&mut self, desired: VoxidConfig) -> Result<(), EngineError> {
        let retry_plan = voxid::engine::EngineReconciler::diff(&self.config, &desired)?;
        let norm = desired.normalized();
        match &retry_plan {
            voxid::engine::ReconcilePlan::NoOp => {
                if self.config != norm {
                    self.config = norm;
                    self.mark_dirty();
                }
                Ok(())
            }
            voxid::engine::ReconcilePlan::LiveCommands {
                commands,
                output_driver_toggles,
                input_driver_toggles,
            } => {
                if let Some(payload) = Self::build_live_commit_payload(
                    &self.config,
                    &norm,
                    self.config_revision,
                    commands,
                    input_driver_toggles,
                    output_driver_toggles,
                ) {
                    match self.send_attached_request(&IpcRequest::LiveCommit(payload))? {
                        IpcResponse::Ack(ack) => {
                            self.config = norm;
                            self.config_revision = ack.config_revision;
                            self.mark_dirty();
                            Ok(())
                        }
                        IpcResponse::RevisionMismatch(mm) => Err(EngineError::Ipc(format!(
                            "config revision conflict after resync (current={})",
                            mm.current_revision
                        ))),
                        IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                        _ => Err(EngineError::Ipc(
                            "unexpected response to retried LiveCommit".to_string(),
                        )),
                    }
                } else {
                    self.send_full_config_commit(norm)
                }
            }
            voxid::engine::ReconcilePlan::Structural { .. }
            | voxid::engine::ReconcilePlan::InputTopology(_) => self.send_full_config_commit(norm),
        }
    }

    /// Synchronizes local `config` and `config_revision` from the resident daemon
    /// if the daemon reports a newer revision (ADR 0162).
    #[cfg(not(target_family = "wasm"))]
    pub fn sync_remote_config_if_stale(&mut self) -> Result<bool, EngineError> {
        if self.mode != RuntimeMode::AttachedClient || self.is_background_commit_pending() {
            return Ok(false);
        }
        let status = match self.send_attached_request(&IpcRequest::Status) {
            Ok(IpcResponse::Status(st)) => st,
            Ok(_) => return Ok(false),
            Err(err) => {
                self.observe_ipc_error(&err);
                return Err(err);
            }
        };
        if status.config_revision == self.config_revision {
            return Ok(false);
        }
        if let IpcResponse::Config(remote) = self.send_attached_request(&IpcRequest::GetConfig)? {
            self.config = remote.normalized();
            self.config_revision = status.config_revision;
            return Ok(true);
        }
        Ok(false)
    }
}
