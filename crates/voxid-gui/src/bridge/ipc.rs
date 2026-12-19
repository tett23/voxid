//! `ipc` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;

/// Ensures Windows child processes never spawn a console window (`CREATE_NO_WINDOW`).
#[cfg(all(unix, not(target_family = "wasm")))]
#[allow(dead_code)]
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
    Failed {
        message: String,
    },
}

/// Abstract daemon restart runner so non-blocking lifecycle transitions can be
/// tested deterministically without invoking real OS service managers (ADR 0174).
pub trait DaemonRestartController: Send + 'static {
    fn restart_and_wait(&self, config_path: &Path, runtime_dir: &Path) -> Result<(), String>;
}

/// Default [`DaemonRestartController`] that invokes `voxid --config <path> daemon restart` (ADR 0174).
#[cfg(all(unix, not(target_family = "wasm")))]
#[derive(Debug, Default)]
pub struct CliDaemonRestartController;

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) fn voxid_cli_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
        if let Some(dir) = resolved.parent() {
            candidates.push(dir.join("voxid"));
        }
    }
    candidates.push(PathBuf::from("voxid"));
    candidates
}

#[cfg(all(unix, not(target_family = "wasm")))]
impl DaemonRestartController for CliDaemonRestartController {
    fn restart_and_wait(&self, config_path: &Path, runtime_dir: &Path) -> Result<(), String> {
        let candidates = voxid_cli_candidates();
        let mut last_err = String::from("voxid binary not found");
        for bin in candidates {
            let mut cmd = std::process::Command::new(&bin);
            apply_windows_no_window(&mut cmd);
            let output = cmd
                .env("VOXID_RUNTIME_DIR", runtime_dir)
                .arg("--config")
                .arg(config_path)
                .args(["daemon", "restart"])
                .output();
            match output {
                Ok(out) if out.status.success() => return Ok(()),
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    let detail = if stderr.is_empty() {
                        format!("exit status {}", out.status)
                    } else {
                        stderr
                    };
                    return Err(detail);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    last_err = format!("{}: {err}", bin.display());
                }
                Err(err) => {
                    return Err(format!("failed to execute {}: {err}", bin.display()));
                }
            }
        }
        Err(last_err)
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) struct DaemonRestartCompletion {
    outcome: DaemonRestartOutcome,
    client: Option<PersistentIpcClient>,
    config: Option<VoxidConfig>,
    status: Option<AudioEngineStatus>,
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) fn read_daemon_lock_pid(runtime_dir: &Path) -> Option<u32> {
    std::fs::read_to_string(voxid::engine::lock_file_path(runtime_dir))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) fn run_daemon_restart_worker(
    controller: &std::sync::Mutex<dyn DaemonRestartController>,
    config_path: &Path,
    runtime_dir: &Path,
    socket_path: &Path,
) -> DaemonRestartCompletion {
    let restart_res = match controller.lock() {
        Ok(guard) => guard.restart_and_wait(config_path, runtime_dir),
        Err(_) => Err("daemon restart controller lock poisoned".to_string()),
    };
    if let Err(message) = restart_res {
        return DaemonRestartCompletion {
            outcome: DaemonRestartOutcome::Failed { message },
            client: None,
            config: None,
            status: None,
        };
    }

    let mut client = PersistentIpcClient::new(socket_path.to_path_buf());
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

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) fn socket_file_path_from_self(socket_path: &Path) -> PathBuf {
    socket_path.to_path_buf()
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) fn fs_remove_if_exists(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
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
    #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient
            && self.daemon_lifecycle_state.is_connected()
            && let Ok(IpcResponse::Status(st)) = self.send_attached_request(&IpcRequest::Status)
        {
            return (st.recording_active, st.recording_elapsed_ms);
        }
        (cached.recording_active, cached.recording_elapsed_ms)
    }

    /// Probes the resident daemon once with `IpcRequest::Status` without draining
    /// waveform buckets or applying internal throttling (ADR 0185).
    ///
    /// Returns the refreshed [`AudioEngineStatus`] on success while preserving any
    /// known daemon PID, or `None` after forwarding IPC errors through
    /// `observe_ipc_error`. Throttling (1000 ms) is enforced by `VoxidApp::poll_tray_backend`.
    pub fn refresh_tray_status_lightweight(&mut self) -> Option<AudioEngineStatus> {
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if self.mode != RuntimeMode::AttachedClient
                || self.shut_down
                || matches!(
                    self.daemon_lifecycle_state,
                    crate::tray::DaemonLifecycleState::Restarting
                )
            {
                return None;
            }
            match self.send_attached_request(&IpcRequest::Status) {
                Ok(IpcResponse::Status(status)) => {
                    let existing_pid = match self.daemon_lifecycle_state {
                        crate::tray::DaemonLifecycleState::Running { pid } => pid,
                        _ => None,
                    };
                    self.daemon_lifecycle_state =
                        crate::tray::DaemonLifecycleState::Running { pid: existing_pid };
                    if let Ok(mut guard) = self.last_attached_status.lock() {
                        *guard = Some(status.clone());
                    }
                    let _ = self.refresh_io_diagnostics();
                    Some(status)
                }
                Err(err) => {
                    self.observe_ipc_error(&err);
                    None
                }
                Ok(_) => None,
            }
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            Ok(false)
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if self.mode != RuntimeMode::AttachedClient
                || matches!(
                    self.daemon_lifecycle_state,
                    crate::tray::DaemonLifecycleState::Restarting
                )
            {
                return Ok(false);
            }
            self.flush_pending_save()?;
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
            let socket_path = self.socket_path.clone();
            let runtime_dir = socket_path
                .parent()
                .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
            let (tx, rx) = std::sync::mpsc::channel();
            self.daemon_restart_rx = Some(rx);

            std::thread::Builder::new()
                .name("voxid-daemon-restart".to_string())
                .spawn(move || {
                    let completion = run_daemon_restart_worker(
                        &*controller,
                        &config_path,
                        &runtime_dir,
                        &socket_path,
                    );
                    let _ = tx.send(completion);
                })
                .map_err(|err| {
                    self.daemon_restart_rx = None;
                    self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error {
                        message: format!("failed to spawn restart worker: {err}"),
                    };
                    EngineError::Ipc(err.to_string())
                })?;
            Ok(true)
        }
    }

    /// Polls for completion of an in-flight daemon restart without blocking (ADR 0174).
    ///
    /// On success, replaces `attached_ipc_client`, re-opens `TelemetryShmReader`
    /// (resetting `last_seq` to `0` and tracking the new `epoch`), or enables
    /// `PollTelemetry` fallback if SHM cannot be opened, syncs `config` /
    /// `config_revision`, and transitions to `DaemonLifecycleState::Running`.
    /// On `protocol_mismatch` or failure, transitions to `DaemonLifecycleState::Error`
    /// without falling back to `RuntimeMode::EmbeddedInGui`.
    pub fn poll_daemon_restart(
        &mut self,
    ) -> Option<(DaemonRestartOutcome, Option<AudioEngineStatus>)> {
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            let rx = self.daemon_restart_rx.as_ref()?;
            let completion = match rx.try_recv() {
                Ok(c) => c,
                Err(std::sync::mpsc::TryRecvError::Empty) => return None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.daemon_restart_rx = None;
                    let message = "daemon restart worker exited unexpectedly".to_string();
                    self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error {
                        message: message.clone(),
                    };
                    return Some((DaemonRestartOutcome::Failed { message }, None));
                }
            };
            self.daemon_restart_rx = None;
            match &completion.outcome {
                DaemonRestartOutcome::Restarted(info) => {
                    if let Some(client) = completion.client {
                        self.attached_ipc_client = Some(std::sync::Mutex::new(client));
                    }
                    let reader = info.telemetry_shm_name.as_deref().and_then(|spec| {
                        voxid::engine::TelemetryShmReader::open_from_spec(spec).ok()
                    });
                    if let Some(r) = reader {
                        self.attached_telemetry_epoch = r.last_epoch();
                        self.attached_telemetry_seq = 0;
                        self.attached_telemetry_poll_enabled = false;
                        self.telemetry_reader = Some(r);
                    } else {
                        self.telemetry_reader = None;
                        self.attached_telemetry_epoch = 0;
                        self.attached_telemetry_seq = 0;
                        self.attached_telemetry_poll_enabled = true;
                    }
                    self.last_telemetry_poll_at = None;
                    if let Some(cfg) = completion.config {
                        self.config = cfg;
                    }
                    self.config_revision = completion
                        .status
                        .as_ref()
                        .map_or(info.config_revision, |st| st.config_revision);
                    self.daemon_lifecycle_state =
                        crate::tray::DaemonLifecycleState::Running { pid: info.pid };
                    if let Ok(mut guard) = self.last_attached_status.lock() {
                        *guard = completion.status.clone();
                    }
                    let _ = self.refresh_io_diagnostics();
                }
                DaemonRestartOutcome::ProtocolMismatch { message, .. }
                | DaemonRestartOutcome::Failed { message } => {
                    self.daemon_lifecycle_state = crate::tray::DaemonLifecycleState::Error {
                        message: message.clone(),
                    };
                }
            }
            Some((completion.outcome, completion.status))
        }
    }

    /// Returns the bound loopback address of `LocalBridgeServer` when active.
    #[must_use]
    pub fn local_bridge_addr(&self) -> Option<std::net::SocketAddr> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.local_bridge.as_ref().map(|b| b.local_addr())
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }

    /// Polls the embedded IPC server and local HTTP/WebSocket bridge when running in `EmbeddedInGui` mode.
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn poll_ipc(&mut self) {
        self.poll_monitor_device_switch();
        self.poll_io_stall_recovery();
        if let Some(server) = self.ipc_server.take() {
            let _ = server.poll(|req| self.handle_embedded_ipc(req));
            self.ipc_server = Some(server);
        }
        if let Some(bridge) = self.local_bridge.take() {
            bridge.poll(|req| self.handle_embedded_ipc(req));
            self.local_bridge = Some(bridge);
        }
        self.poll_obs_events();
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn ipc_engine_result(res: Result<(), EngineError>) -> IpcResponse {
        match res {
            Ok(()) => IpcResponse::Ok,
            Err(e) => IpcResponse::Error {
                code: "engine_error".to_string(),
                message: e.to_string(),
            },
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn ipc_not_found(code: &str, kind: &str, id: &str) -> IpcResponse {
        IpcResponse::Error {
            code: code.to_string(),
            message: format!("unknown {kind} `{id}`"),
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn handle_embedded_ipc(&mut self, req: IpcRequest) -> IpcResponse {
        if let Some(rt) = self.runtime.as_mut()
            && let Some(resp) = rt.handle_bgm_se_ipc_request(&req)
        {
            self.config.bgm_deck = rt.config().bgm_deck.clone();
            self.mark_dirty();
            return resp;
        }
        match req {
            IpcRequest::Hello { protocol_version } => voxid::engine::negotiate_hello_response(
                protocol_version,
                None,
                self.config_revision(),
            ),
            IpcRequest::PollTelemetry { epoch, .. } => IpcResponse::TelemetryBatch {
                epoch,
                latest_seq: 0,
                buckets: Vec::new(),
            },
            IpcRequest::Status => IpcResponse::Status(self.status()),
            IpcRequest::DevicesList { .. } | IpcRequest::GetConfig => {
                IpcResponse::Config(self.config.clone())
            }
            IpcRequest::CatalogList => match self.refresh_catalog() {
                Ok(snap) => IpcResponse::Catalog(snap),
                Err(e) => IpcResponse::Error {
                    code: "catalog_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::SendCommand(cmd) => Self::ipc_engine_result(self.dispatch_command(cmd)),
            IpcRequest::DevicesMute { id, kind, muted } => {
                if kind.as_deref() != Some("output")
                    && let Some(idx) = self.config.inputs.iter().position(|d| d.id == id)
                {
                    Self::ipc_engine_result(self.set_input_mute(ChannelId(idx as u32), muted))
                } else if kind.as_deref() != Some("input")
                    && let Some(idx) = self.config.outputs.iter().position(|d| d.id == id)
                {
                    Self::ipc_engine_result(
                        self.set_bus_mute(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), muted),
                    )
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::BusMute { id, muted } => {
                if let Some(idx) = self.config.outputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(
                        self.set_bus_mute(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), muted),
                    )
                } else {
                    Self::ipc_not_found("bus_not_found", "bus", &id)
                }
            }
            IpcRequest::GroupEnabled { id, enabled } => {
                if let Some(idx) = self.config.groups.iter().position(|g| g.id == id) {
                    Self::ipc_engine_result(self.set_group_enabled(GroupId(idx as u32), enabled))
                } else {
                    Self::ipc_not_found("group_not_found", "group", &id)
                }
            }
            IpcRequest::DevicesPan { id, pan } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(self.set_input_pan(ChannelId(idx as u32), pan))
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::DevicesSolo { id, solo } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(self.set_input_solo_mode(ChannelId(idx as u32), solo))
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::DevicesPhase { id, phase_invert } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(
                        self.set_input_phase_invert(ChannelId(idx as u32), phase_invert),
                    )
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::DevicesDelay { id, ms } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(self.set_input_delay_ms(ChannelId(idx as u32), ms))
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::DevicesBypass { id, bypass } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(self.set_input_bypass(ChannelId(idx as u32), bypass))
                } else {
                    Self::ipc_not_found("device_not_found", "device", &id)
                }
            }
            IpcRequest::GroupGain { id, db } => {
                if let Some(idx) = self.config.groups.iter().position(|g| g.id == id) {
                    Self::ipc_engine_result(self.set_group_gain_db(GroupId(idx as u32), db))
                } else {
                    Self::ipc_not_found("group_not_found", "group", &id)
                }
            }
            IpcRequest::GroupSolo { id, solo } => {
                if let Some(idx) = self.config.groups.iter().position(|g| g.id == id) {
                    Self::ipc_engine_result(self.set_group_solo(GroupId(idx as u32), solo))
                } else {
                    Self::ipc_not_found("group_not_found", "group", &id)
                }
            }
            IpcRequest::BusGain { id, db } => {
                if let Some(idx) = self.config.outputs.iter().position(|d| d.id == id) {
                    Self::ipc_engine_result(
                        self.set_bus_gain_db(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), db),
                    )
                } else {
                    Self::ipc_not_found("bus_not_found", "bus", &id)
                }
            }
            IpcRequest::SendSet {
                input_id,
                output_id,
                level_db,
                tap,
            } => {
                if let (Some(in_idx), Some(out_idx)) = (
                    self.config.inputs.iter().position(|d| d.id == input_id),
                    self.config.outputs.iter().position(|d| d.id == output_id),
                ) {
                    let existing = self
                        .config
                        .sends
                        .iter()
                        .find(|s| s.input_id == input_id && s.output_id == output_id);
                    let mode = match tap.or_else(|| existing.map(|s| s.tap)) {
                        Some(ConfigSendTap::PreFader) => PrePostMode::PreFader,
                        _ => PrePostMode::PostFader,
                    };
                    let enabled = existing.is_none_or(|s| s.enabled);
                    Self::ipc_engine_result(self.set_send(
                        ChannelId(in_idx as u32),
                        BusId(out_idx as u32),
                        level_db,
                        mode,
                        enabled,
                    ))
                } else {
                    IpcResponse::Error {
                        code: "send_not_found".to_string(),
                        message: format!("unknown send `{input_id}` -> `{output_id}`"),
                    }
                }
            }
            IpcRequest::ReloadConfig
            | IpcRequest::ProfileUse { .. }
            | IpcRequest::SnapshotApply { .. } => match vfs::load_config(&self.config_path) {
                Ok(Some(cfg)) => match self.apply_structural_config(cfg) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => IpcResponse::Error {
                        code: "reload_failed".to_string(),
                        message: e.to_string(),
                    },
                },
                Ok(None) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "reload_failed".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::DevicesGain { id, db } => {
                if let Some(idx) = self.config.inputs.iter().position(|d| d.id == id) {
                    match self.set_input_gain_db(ChannelId(idx as u32), db) {
                        Ok(()) => IpcResponse::Ok,
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else if let Some(idx) = self.config.outputs.iter().position(|d| d.id == id) {
                    match self.set_bus_gain_db(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), db)
                    {
                        Ok(()) => IpcResponse::Ok,
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else {
                    IpcResponse::Error {
                        code: "device_not_found".to_string(),
                        message: format!("unknown device `{id}`"),
                    }
                }
            }
            IpcRequest::MonitorSet { device } => match self.set_monitor_device(device) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "engine_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::BusMonitor { id, enabled } => {
                if let Some(idx) = self.config.outputs.iter().position(|d| d.id == id) {
                    match self
                        .set_bus_monitor(ChannelId(OUTPUT_CHANNEL_ID_OFFSET + idx as u32), enabled)
                    {
                        Ok(()) => IpcResponse::Ok,
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else {
                    IpcResponse::Error {
                        code: "bus_not_found".to_string(),
                        message: format!("unknown bus `{id}`"),
                    }
                }
            }
            IpcRequest::InputTrigger { id } => match self.trigger_one_shot(&id) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "engine_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::InputStop { id } => match self.stop_file_source(&id) {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "engine_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::InputLoopPlay { id, playing } => {
                match self.set_loop_playing(&id, playing) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => IpcResponse::Error {
                        code: "engine_error".to_string(),
                        message: e.to_string(),
                    },
                }
            }
            IpcRequest::Shutdown => IpcResponse::Ok,
            IpcRequest::ProfilerStatus => {
                if let Some(rt) = self.runtime.as_mut() {
                    IpcResponse::ProfilerReport(rt.profiler_report(15))
                } else {
                    let mut agg = voxid::profiler::ProfilerAggregator::new(2_666_667);
                    voxid::profiler::drain_global_samples(&mut agg);
                    IpcResponse::ProfilerReport(agg.report(15))
                }
            }
            IpcRequest::ProfilerControl { enabled, reset } => {
                if let Some(rt) = self.runtime.as_mut() {
                    rt.set_profiler_enabled(enabled);
                    if reset {
                        rt.reset_profiler();
                    }
                } else {
                    voxid::profiler::set_enabled(enabled);
                    if reset {
                        voxid::profiler::reset_global_profiler();
                    }
                }
                IpcResponse::Ok
            }
            IpcRequest::ProfilerReport { top_n } => {
                if let Some(rt) = self.runtime.as_mut() {
                    IpcResponse::ProfilerReport(rt.profiler_report(top_n))
                } else {
                    let mut agg = voxid::profiler::ProfilerAggregator::new(2_666_667);
                    voxid::profiler::drain_global_samples(&mut agg);
                    IpcResponse::ProfilerReport(agg.report(top_n))
                }
            }
            IpcRequest::ProfilerTrace => {
                if let Some(rt) = self.runtime.as_mut() {
                    IpcResponse::ProfilerTraceJson(rt.profiler_trace_json())
                } else {
                    let mut agg = voxid::profiler::ProfilerAggregator::new(2_666_667);
                    voxid::profiler::drain_global_samples(&mut agg);
                    IpcResponse::ProfilerTraceJson(agg.to_chrome_trace_json())
                }
            }
            IpcRequest::IoDiagnostics => {
                IpcResponse::IoDiagnostics(self.local_io_diagnostics_snapshot().unwrap_or_default())
            }
            IpcRequest::SetHowlingProtectionMode { mode } => {
                match self.set_howling_protection_mode(mode) {
                    Ok(()) => IpcResponse::Ok,
                    Err(e) => IpcResponse::Error {
                        code: "engine_error".to_string(),
                        message: e.to_string(),
                    },
                }
            }
            IpcRequest::ResetHowlingGuard => match self.reset_howling_guard() {
                Ok(()) => IpcResponse::Ok,
                Err(e) => IpcResponse::Error {
                    code: "engine_error".to_string(),
                    message: e.to_string(),
                },
            },
            IpcRequest::StartRecording { target } => {
                if let Some(rt) = self.runtime.as_mut() {
                    match rt.start_recording(&self.config_path, target) {
                        Ok(_) => {
                            self.ipc_recording_dirty = true;
                            IpcResponse::Status(self.status())
                        }
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else {
                    IpcResponse::Error {
                        code: "not_running".to_string(),
                        message: "embedded runtime is not active".to_string(),
                    }
                }
            }
            IpcRequest::StopRecording => {
                if let Some(rt) = self.runtime.as_mut() {
                    match rt.stop_recording() {
                        Ok(_) => {
                            self.ipc_recording_dirty = true;
                            IpcResponse::Status(self.status())
                        }
                        Err(e) => IpcResponse::Error {
                            code: "engine_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                } else {
                    IpcResponse::Error {
                        code: "not_running".to_string(),
                        message: "embedded runtime is not active".to_string(),
                    }
                }
            }
            IpcRequest::SetRecordingOutputDir { output_dir } => {
                let mut next = self.config.clone();
                next.recording.output_dir = output_dir.clone();
                if let Err(e) = next.validate() {
                    return IpcResponse::Error {
                        code: "invalid_config".to_string(),
                        message: e.to_string(),
                    };
                }
                if let Some(rt) = self.runtime.as_mut()
                    && let Err(e) = rt.set_recording_output_dir(output_dir)
                {
                    return IpcResponse::Error {
                        code: "engine_error".to_string(),
                        message: e.to_string(),
                    };
                }
                self.config = next;
                self.sync_runtime_config();
                self.ipc_recording_dirty = true;
                IpcResponse::Ok
            }
            IpcRequest::CommitConfig { config } => match self.commit(*config) {
                Ok(()) => IpcResponse::Config(self.config.clone()),
                Err(err) => IpcResponse::Error {
                    code: "commit_failed".to_string(),
                    message: err.to_string(),
                },
            },
            IpcRequest::LiveCommit(payload) => {
                if let Some(rt) = self.runtime.as_mut() {
                    match voxid::engine::apply_live_commit_on_runtime(
                        rt,
                        &payload,
                        self.io_driver.as_mut(),
                    ) {
                        Ok(Ok(ack)) => {
                            self.backend_warnings.extend(rt.take_backend_warnings());
                            self.config = rt.config().clone();
                            self.config_revision = ack.config_revision;
                            self.mark_dirty();
                            IpcResponse::Ack(ack)
                        }
                        Ok(Err(mismatch)) => IpcResponse::RevisionMismatch(mismatch),
                        Err(err) => Self::ipc_engine_result(Err(err)),
                    }
                } else {
                    Self::ipc_engine_result(Err(EngineError::NotRunning))
                }
            }
            IpcRequest::BgmPlay { .. }
            | IpcRequest::BgmStop { .. }
            | IpcRequest::BgmSwitch { .. }
            | IpcRequest::BgmSetFade { .. }
            | IpcRequest::SeEnqueue { .. }
            | IpcRequest::SeClearQueue { .. }
            | IpcRequest::SeQueueStatus { .. } => IpcResponse::Error {
                code: "not_running".to_string(),
                message: "audio engine runtime is not active".to_string(),
            },
        }
    }

    /// Exposes IPC request handling for integration tests.
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn handle_ipc_request_for_test(&mut self, req: IpcRequest) -> IpcResponse {
        self.handle_embedded_ipc(req)
    }

    /// Pushes an externally received [`WaveformBucket`] into the attached client ring.
    #[cfg(all(unix, not(target_family = "wasm")))]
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

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn send_attached_request(
        &self,
        req: &IpcRequest,
    ) -> Result<IpcResponse, EngineError> {
        #[cfg(test)]
        self.attached_request_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(ref client) = self.attached_ipc_client {
            return client
                .lock()
                .map_err(|_| EngineError::Ipc("attached IPC client lock poisoned".to_string()))?
                .send(req);
        }
        send_ipc_request(&self.socket_path, req)
    }

    #[cfg(all(test, unix, not(target_family = "wasm")))]
    pub(crate) fn attached_request_count(&self) -> usize {
        self.attached_request_count
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(all(test, unix, not(target_family = "wasm")))]
    pub(crate) fn reset_attached_request_count(&self) {
        self.attached_request_count
            .store(0, std::sync::atomic::Ordering::Relaxed);
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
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

    #[cfg(all(unix, not(target_family = "wasm")))]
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
                Ok(())
            }
            IpcResponse::Ok => {
                self.config = norm;
                self.mark_dirty();
                Ok(())
            }
            IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
            _ => {
                self.config = norm;
                Ok(())
            }
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn resync_and_retry_commit(
        &mut self,
        desired: VoxidConfig,
    ) -> Result<(), EngineError> {
        let remote = match self.send_attached_request(&IpcRequest::GetConfig)? {
            IpcResponse::Config(cfg) => cfg.normalized(),
            IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
            _ => {
                return Err(EngineError::Ipc(
                    "unexpected response to GetConfig during revision resync".to_string(),
                ));
            }
        };
        let status_rev = match self.send_attached_request(&IpcRequest::Status)? {
            IpcResponse::Status(st) => st.config_revision,
            IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
            _ => {
                return Err(EngineError::Ipc(
                    "unexpected response to Status during revision resync".to_string(),
                ));
            }
        };
        self.config = remote;
        self.config_revision = status_rev;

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
            voxid::engine::ReconcilePlan::Structural { .. } => self.send_full_config_commit(norm),
        }
    }

    /// Synchronizes local `config` and `config_revision` from the resident daemon
    /// if the daemon reports a newer revision (ADR 0162).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn sync_remote_config_if_stale(&mut self) -> Result<bool, EngineError> {
        if self.mode != RuntimeMode::AttachedClient {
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
