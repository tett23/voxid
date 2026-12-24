//! `startup` submodule of `GuiEngineBridge` (root ADR 0178, root ADR 0226).
//!
//! On every native OS the GUI only attaches to the resident daemon: it sends
//! `Hello` to the engine endpoint, and when no daemon answers it starts
//! `voxid run --foreground` as a detached child and retries `Hello` (root ADR
//! 0226 section 1). The GUI never creates an `AudioEngineRuntime`, takes
//! `engine.lock`, or opens the engine endpoint itself outside `wasm32`.

use super::*;

/// Starts the resident daemon as a detached child for
/// `(config_path, runtime_dir, config_exists)` (root ADR 0226 section 1).
#[cfg(not(target_family = "wasm"))]
pub type DaemonSpawnerFn = fn(&Path, &Path, bool) -> Result<(), EngineError>;

/// How long startup and reinitialization wait for an auto-started daemon to
/// answer `Hello` (root ADR 0162).
#[cfg(not(target_family = "wasm"))]
pub const DAEMON_AUTOSTART_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(not(target_family = "wasm"))]
const TEST_DAEMON_READY_TIMEOUT: Duration = Duration::from_secs(20);

#[cfg(not(target_family = "wasm"))]
pub(crate) struct AttachedDaemonInfo {
    config: VoxidConfig,
    config_revision: u64,
    telemetry_reader: Option<voxid::engine::TelemetryShmReader>,
    poll_enabled: bool,
    client: PersistentIpcClient,
}

/// `Send` startup payload produced on a background thread and assembled into a
/// [`GuiEngineBridge`] on the UI thread (root ADR 0218, root ADR 0226).
#[cfg(not(target_family = "wasm"))]
pub(crate) struct PreparedBridgeReinit {
    config_path: PathBuf,
    runtime_dir: PathBuf,
    info: Box<AttachedDaemonInfo>,
    /// Text of `config.toml` before the daemon was asked for its configuration (root ADR 0241).
    config_text: Option<String>,
    /// Set when loading `config.toml` moved file inputs to decks (root ADR 0223).
    migration: Option<voxid::config::MigrationReport>,
    test_daemon: Option<TestDaemon>,
}

/// Daemon that a test runs on a thread of its own process through
/// [`voxid::host::run_headless_daemon_with`] (root ADR 0226 section 11).
///
/// Dropping it sets the stop flag and joins the thread, which releases
/// `engine.lock` and the engine endpoint.
#[cfg(not(target_family = "wasm"))]
pub struct TestDaemon {
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<(), String>>>,
}

#[cfg(not(target_family = "wasm"))]
impl TestDaemon {
    /// Starts a daemon for `config_path` whose lock, endpoint, telemetry, log,
    /// and virtual-device SHM all live under `runtime_dir`, and waits until it
    /// answers `Hello`. A missing `config.toml` starts with the defaults.
    pub fn start(config_path: &Path, runtime_dir: &Path) -> Result<Self, EngineError> {
        std::fs::create_dir_all(runtime_dir).map_err(|e| EngineError::Ipc(e.to_string()))?;
        let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let options = voxid::host::DaemonRunOptions {
            runtime_dir: runtime_dir.to_path_buf(),
            allow_missing_config: true,
            wait_for_lock: false,
            stop_flag: Arc::clone(&stop_flag),
            telemetry_shm_spec: Some(format!(
                "file:{}",
                runtime_dir.join("telemetry.shm").display()
            )),
            // `VOXID_TEST_SHM_FILE` wins, as for the daemon itself (ADR 0148); otherwise the
            // SHM stays in the test's runtime directory, away from the driver's file.
            virtual_shm_file: Some(
                std::env::var_os("VOXID_TEST_SHM_FILE")
                    .map_or_else(|| runtime_dir.join("voxid-shm-v1"), PathBuf::from),
            ),
            log_dir: Some(runtime_dir.join("logs")),
        };
        let config_path = config_path.to_path_buf();
        let thread = std::thread::Builder::new()
            .name("voxid-test-daemon".to_string())
            .spawn(move || {
                let hooks = voxid::host::HeadlessDaemonHooks {
                    install_stop_handler: Box::new(|_| Ok(())),
                    #[cfg(target_os = "linux")]
                    open_virtual_backend: Box::new(|| {
                        let (backend, warning) =
                            voxid_pipewire::linux::PipeWireBackend::open_default();
                        let ring_arena = backend.virtual_ring_arena();
                        voxid::host::LinuxVirtualBackend {
                            backend: Box::new(backend),
                            ring_arena,
                            warning,
                        }
                    }),
                };
                voxid::host::run_headless_daemon_with(&config_path, options, hooks)
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| EngineError::Ipc(format!("failed to spawn test daemon: {e}")))?;
        let mut daemon = Self {
            stop_flag,
            thread: Some(thread),
        };
        daemon.wait_until_ready(runtime_dir)?;
        Ok(daemon)
    }

    fn wait_until_ready(&mut self, runtime_dir: &Path) -> Result<(), EngineError> {
        let endpoint = engine_endpoint(runtime_dir);
        let deadline = Instant::now() + TEST_DAEMON_READY_TIMEOUT;
        loop {
            if PersistentIpcClient::new(&endpoint)
                .connect_and_hello()
                .is_ok()
            {
                return Ok(());
            }
            if self.thread.as_ref().is_some_and(|t| t.is_finished()) {
                let detail = match self.thread.take().map(std::thread::JoinHandle::join) {
                    Some(Ok(Err(err))) => err,
                    Some(Err(_)) => "test daemon panicked".to_string(),
                    _ => "test daemon exited".to_string(),
                };
                return Err(EngineError::Ipc(format!("test daemon failed: {detail}")));
            }
            if Instant::now() >= deadline {
                return Err(EngineError::NotRunning);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl Drop for TestDaemon {
    fn drop(&mut self) {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Asks the daemon for `Hello` and its configuration once. Returns `Ok(None)` when it did not
/// answer, so that the caller may ask again until its deadline (root ADR 0226 section 1).
#[cfg(not(target_family = "wasm"))]
pub(super) fn try_attach_daemon(
    endpoint: &IpcEndpoint,
    allow_legacy_mock: bool,
    fallback_config: &VoxidConfig,
) -> Result<Option<AttachedDaemonInfo>, EngineError> {
    let mut client =
        PersistentIpcClient::new(endpoint).with_legacy_mock_fallback(allow_legacy_mock);
    match client.try_hello() {
        Ok(IpcResponse::Hello {
            protocol_version,
            telemetry_shm_name,
            config_revision,
            ..
        }) => {
            if protocol_version != voxid::engine::IPC_PROTOCOL_VERSION {
                return Err(EngineError::ProtocolMismatch {
                    expected: voxid::engine::IPC_PROTOCOL_VERSION,
                    actual: protocol_version,
                    message: format!(
                        "IPC protocol mismatch: client={}, daemon={protocol_version}",
                        voxid::engine::IPC_PROTOCOL_VERSION
                    ),
                });
            }
            let config = match client.send(&IpcRequest::GetConfig) {
                Ok(IpcResponse::Config(remote)) => remote.normalized(),
                Ok(_) | Err(_) => return Ok(None),
            };
            let telemetry_reader = telemetry_shm_name
                .as_deref()
                .and_then(|spec| voxid::engine::TelemetryShmReader::open_from_spec(spec).ok());
            let poll_enabled = telemetry_reader.is_none();
            Ok(Some(AttachedDaemonInfo {
                config,
                config_revision,
                telemetry_reader,
                poll_enabled,
                client,
            }))
        }
        Ok(IpcResponse::Ok) if allow_legacy_mock => {
            // Backward compatibility for test mock servers that only answer Status/GetConfig.
            if let Ok(IpcResponse::Status(st)) = client.send(&IpcRequest::Status) {
                let config = match client.send(&IpcRequest::GetConfig) {
                    Ok(IpcResponse::Config(remote)) => remote.normalized(),
                    _ => fallback_config.clone(),
                };
                Ok(Some(AttachedDaemonInfo {
                    config,
                    config_revision: st.config_revision,
                    telemetry_reader: None,
                    poll_enabled: false,
                    client,
                }))
            } else {
                Ok(None)
            }
        }
        Ok(IpcResponse::Error { code, .. }) if allow_legacy_mock && code == "invalid_request" => {
            if let Ok(IpcResponse::Status(st)) = client.send(&IpcRequest::Status) {
                let config = match client.send(&IpcRequest::GetConfig) {
                    Ok(IpcResponse::Config(remote)) => remote.normalized(),
                    _ => fallback_config.clone(),
                };
                Ok(Some(AttachedDaemonInfo {
                    config,
                    config_revision: st.config_revision,
                    telemetry_reader: None,
                    poll_enabled: false,
                    client,
                }))
            } else {
                Ok(None)
            }
        }
        Err(HelloFailure::Unanswered(_)) => Ok(None),
        Err(HelloFailure::Rejected(err)) => Err(err),
        Ok(_) => Err(EngineError::Ipc(
            "unexpected IPC response to Hello handshake".to_string(),
        )),
    }
}

/// Arguments of the auto-started daemon: `--allow-missing-config` only when
/// `config.toml` does not exist (root ADR 0226 section 1 step 3, `I7`).
#[cfg(not(target_family = "wasm"))]
#[must_use]
pub fn daemon_autostart_args(config_path: &Path, config_exists: bool) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "--config".into(),
        config_path.as_os_str().to_owned(),
        "run".into(),
        "--foreground".into(),
    ];
    if !config_exists {
        args.push("--allow-missing-config".into());
    }
    args
}

/// Starts `voxid run --foreground` detached from the GUI: `setsid` on Unix,
/// `DETACHED_PROCESS | CREATE_NO_WINDOW` on Windows (root ADR 0226 section 1).
#[cfg(not(target_family = "wasm"))]
pub(super) fn spawn_default_detached_daemon(
    config_path: &Path,
    runtime_dir: &Path,
    config_exists: bool,
) -> Result<(), EngineError> {
    let mut last_err = None;
    for bin in voxid_cli_candidates() {
        let mut cmd = std::process::Command::new(&bin);
        cmd.args(daemon_autostart_args(config_path, config_exists))
            .env("VOXID_RUNTIME_DIR", runtime_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        detach_daemon_command(&mut cmd);
        match cmd.spawn() {
            Ok(_) => return Ok(()),
            Err(err) => last_err = Some(err),
        }
    }
    Err(EngineError::Ipc(format!(
        "failed to auto-start voxid daemon: {}",
        last_err.map_or_else(|| "voxid binary not found".to_string(), |e| e.to_string())
    )))
}

#[cfg(unix)]
pub(super) fn detach_daemon_command(cmd: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `setsid` is async-signal-safe and detaches the child daemon.
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
}

#[cfg(target_os = "windows")]
pub(super) fn detach_daemon_command(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
}

#[cfg(not(target_family = "wasm"))]
fn default_hal_dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        PathBuf::new()
    } else {
        PathBuf::from(HAL_PLUGIN_DIR)
    }
}

impl GuiEngineBridge {
    /// Starts `voxid-gui` by attaching to the resident daemon, auto-starting it
    /// when it does not answer (root ADR 0226 section 1).
    ///
    /// Fails without any in-process fallback when neither works, including on
    /// `protocol_mismatch` (root ADR 0162 `I2`/`I5`, root ADR 0226 `I6`).
    #[cfg(not(target_family = "wasm"))]
    pub fn startup(config_path: PathBuf, runtime_dir: PathBuf) -> Result<Self, EngineError> {
        Self::startup_with_spawner(
            config_path,
            runtime_dir,
            DAEMON_AUTOSTART_TIMEOUT,
            spawn_default_detached_daemon,
        )
    }

    /// Starts `voxid-gui` with an explicit auto-start timeout and daemon
    /// spawner (used by integration tests, root ADR 0162, root ADR 0226).
    #[cfg(not(target_family = "wasm"))]
    pub fn startup_with_spawner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        autostart_timeout: Duration,
        spawn_daemon: impl FnOnce(&Path, &Path, bool) -> Result<(), EngineError>,
    ) -> Result<Self, EngineError> {
        Self::prepare_with_spawner_inner(config_path, runtime_dir, autostart_timeout, spawn_daemon)
            .map(Self::finish_reinit)
    }

    /// Prepares a `Send` bridge startup payload on a worker thread with an
    /// optional spawner (`None` uses the detached `voxid run`) (root ADR 0218,
    /// root ADR 0220, root ADR 0226).
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn prepare_reinit(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        autostart_timeout: Duration,
        spawn_daemon: Option<DaemonSpawnerFn>,
    ) -> Result<PreparedBridgeReinit, EngineError> {
        Self::prepare_with_spawner_inner(
            config_path,
            runtime_dir,
            autostart_timeout,
            spawn_daemon.unwrap_or(spawn_default_detached_daemon),
        )
    }

    /// Finishes assembling a [`GuiEngineBridge`] on the UI thread from a `Send`
    /// [`PreparedBridgeReinit`] payload produced on a worker thread (root ADR 0218).
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn finish_reinit(prepared: PreparedBridgeReinit) -> Self {
        let PreparedBridgeReinit {
            config_path,
            runtime_dir,
            info,
            config_text,
            migration,
            test_daemon,
        } = prepared;
        let mut bridge = Self::new_attached(config_path, runtime_dir, *info, test_daemon);
        bridge.last_written_toml = config_text;
        if let Some(report) = migration {
            bridge.announce_migration(&report);
        }
        bridge
    }

    #[cfg(not(target_family = "wasm"))]
    fn prepare_with_spawner_inner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        autostart_timeout: Duration,
        spawn_daemon: impl FnOnce(&Path, &Path, bool) -> Result<(), EngineError>,
    ) -> Result<PreparedBridgeReinit, EngineError> {
        let config_text = std::fs::read_to_string(&config_path).ok();
        let loaded = vfs::load_config_with_report(&config_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let config_exists = loaded.is_some();
        let (config, migration) = loaded.unwrap_or_default();
        let config = config.normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let endpoint = engine_endpoint(&runtime_dir);
        let attached = |info: AttachedDaemonInfo, config_path: PathBuf, runtime_dir: PathBuf| {
            PreparedBridgeReinit {
                config_path,
                runtime_dir,
                info: Box::new(info),
                config_text: config_text.clone(),
                migration: migration.clone(),
                test_daemon: None,
            }
        };
        if let Some(info) = try_attach_daemon(&endpoint, true, &config)? {
            return Ok(attached(info, config_path, runtime_dir));
        }
        // Avoid spawning a duplicate daemon if another process already holds engine.lock (root ADR 0220).
        if !voxid::engine::is_runtime_lock_held(&runtime_dir) {
            spawn_daemon(&config_path, &runtime_dir, config_exists)?;
        }
        let deadline = Instant::now() + autostart_timeout;
        loop {
            match try_attach_daemon(&endpoint, true, &config)? {
                Some(info) => return Ok(attached(info, config_path, runtime_dir)),
                None if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                None if voxid::engine::is_runtime_lock_held(&runtime_dir) => {
                    return Err(EngineError::AlreadyRunning);
                }
                None => return Err(EngineError::NotRunning),
            }
        }
    }

    /// Starts a daemon on a thread of the test process with everything under
    /// `runtime_dir` (root ADR 0226 section 11) and attaches to it as
    /// `AttachedClient`. The daemon stops when the bridge shuts down or drops.
    ///
    /// When a daemon of the test (a mock) already owns `runtime_dir`, attaches
    /// to it instead and never auto-starts a `voxid` process.
    #[cfg(not(target_family = "wasm"))]
    pub fn startup_for_test(
        config_path: PathBuf,
        runtime_dir: PathBuf,
    ) -> Result<Self, EngineError> {
        Self::prepare_for_test(config_path, runtime_dir).map(Self::finish_reinit)
    }

    /// Worker-thread half of [`Self::startup_for_test`] used by reinitialization.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn prepare_for_test(
        config_path: PathBuf,
        runtime_dir: PathBuf,
    ) -> Result<PreparedBridgeReinit, EngineError> {
        let never_spawn = |_: &Path, _: &Path, _: bool| Err(EngineError::NotRunning);
        if voxid::engine::is_runtime_lock_held(&runtime_dir)
            || PersistentIpcClient::new(engine_endpoint(&runtime_dir))
                .connect_and_hello()
                .is_ok()
        {
            return Self::prepare_with_spawner_inner(
                config_path,
                runtime_dir,
                DAEMON_AUTOSTART_TIMEOUT,
                never_spawn,
            );
        }
        let daemon = TestDaemon::start(&config_path, &runtime_dir)?;
        let mut prepared = Self::prepare_with_spawner_inner(
            config_path,
            runtime_dir,
            TEST_DAEMON_READY_TIMEOUT,
            never_spawn,
        )?;
        prepared.test_daemon = Some(daemon);
        Ok(prepared)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn new_attached(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        info: AttachedDaemonInfo,
        test_daemon: Option<TestDaemon>,
    ) -> Self {
        let profiles = vfs::list_profiles(&config_path).unwrap_or_default();
        let config_profiles = vfs::list_config_profiles(&config_path).unwrap_or_default();
        let (wf_tx, wf_rx) = WaveformRing::new(voxid::ui_state::WAVEFORM_RING_CAPACITY);
        let (config_watcher, config_watch_rx) = start_config_watcher(&config_path);
        let attached_telemetry_epoch = info
            .telemetry_reader
            .as_ref()
            .map_or(0, voxid::engine::TelemetryShmReader::last_epoch);
        let initial_pid = read_daemon_lock_pid(&runtime_dir);
        let endpoint = engine_endpoint(&runtime_dir);
        let BridgeCore {
            mode,
            daemon_lifecycle_state,
            config_path,
            config,
            pending_save,
            config_save_count,
            last_written_toml,
            shut_down,
            obs_warnings,
            runtime,
        } = BridgeCore::new(
            RuntimeMode::AttachedClient,
            crate::tray::DaemonLifecycleState::Running { pid: initial_pid },
            config_path,
            info.config,
            None,
        );
        let platform::PlatformProviders {
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
        } = platform::default_providers();
        let mut bridge = Self {
            mode,
            daemon_lifecycle_state,
            daemon_restart_rx: None,
            daemon_restart_controller: Arc::new(std::sync::Mutex::new(CliDaemonRestartController)),
            config_path,
            config,
            pending_save,
            last_dirty_at: None,
            config_save_count,
            #[cfg(test)]
            structural_rebuilds: 0,
            #[cfg(test)]
            attached_request_count: std::sync::atomic::AtomicUsize::new(0),
            last_written_toml,
            sent_before_busy: None,
            config_watcher,
            config_watch_rx,
            pending_config_reload_at: None,
            shut_down,
            endpoint,
            runtime_dir,
            attached_ipc_client: Some(std::sync::Mutex::new(info.client)),
            poll: super::daemon_poll::DaemonPoll::default(),
            obs_ws_client: None,
            obs_connection_state: ObsConnectionState::Disabled,
            obs_warnings,
            runtime,
            io_driver: None,
            monitor_switch_rx: None,
            monitor_switch_pending_restart: false,
            io_stall_monitor: voxid::io::IoStallMonitor::new(0, 0, Instant::now()),
            pending_buffer_switch: None,
            attached_wf_tx: Some(wf_tx),
            attached_wf_rx: Some(wf_rx),
            telemetry_reader: info.telemetry_reader,
            attached_telemetry_epoch,
            attached_telemetry_seq: 0,
            attached_telemetry_poll_enabled: info.poll_enabled,
            last_telemetry_poll_at: None,
            config_revision: info.config_revision,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
            catalog_overridden: false,
            platform: Platform::current(),
            hal_dir: default_hal_dir(),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
            profiles,
            config_profiles,
            backend_warnings: Vec::new(),
            notices: Vec::new(),
            recent_io_warnings: std::collections::VecDeque::new(),
            last_attached_status: std::sync::Mutex::new(None),
            last_attached_io_diagnostics: None,
            io_diagnostics_unavailable_over_ipc: false,
            seen_daemon_warnings: Vec::new(),
            observed_recording: None,
            last_recording_poll: None,
            structural_graph_swap_count: 0,
            preview: super::preview::PreviewClient::default(),
            test_daemon,
        };
        if let Ok(IpcResponse::Status(status)) = bridge.send_attached_request(&IpcRequest::Status) {
            bridge.observe_recording_status(&status);
            if let Ok(mut guard) = bridge.last_attached_status.lock() {
                *guard = Some(status);
            }
        }
        bridge.refresh_io_diagnostics();
        bridge
    }

    /// Creates an in-process bridge for `wasm32` targets without filesystem or IPC.
    pub fn new_wasm(config: VoxidConfig) -> Result<Self, EngineError> {
        let config = config.normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::WasmInProcess)?;

        let BridgeCore {
            mode,
            daemon_lifecycle_state,
            config_path,
            config,
            pending_save,
            config_save_count,
            last_written_toml,
            shut_down,
            obs_warnings,
            runtime,
        } = BridgeCore::new(
            RuntimeMode::WasmInProcess,
            crate::tray::DaemonLifecycleState::Embedded,
            PathBuf::from("config.toml"),
            config,
            Some(runtime),
        );
        let platform::PlatformProviders {
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            #[cfg(not(target_family = "wasm"))]
            windows_probe,
        } = platform::wasm::default_providers();
        Ok(Self {
            mode,
            daemon_lifecycle_state,
            #[cfg(not(target_family = "wasm"))]
            daemon_restart_rx: None,
            #[cfg(not(target_family = "wasm"))]
            daemon_restart_controller: Arc::new(std::sync::Mutex::new(CliDaemonRestartController)),
            config_path,
            config,
            pending_save,
            #[cfg(not(target_family = "wasm"))]
            last_dirty_at: None,
            config_save_count,
            #[cfg(test)]
            structural_rebuilds: 0,
            #[cfg(test)]
            attached_request_count: std::sync::atomic::AtomicUsize::new(0),
            last_written_toml,
            #[cfg(not(target_family = "wasm"))]
            sent_before_busy: None,
            #[cfg(not(target_family = "wasm"))]
            config_watcher: None,
            #[cfg(not(target_family = "wasm"))]
            config_watch_rx: None,
            #[cfg(not(target_family = "wasm"))]
            pending_config_reload_at: None,
            shut_down,
            #[cfg(not(target_family = "wasm"))]
            endpoint: engine_endpoint(Path::new("")),
            #[cfg(not(target_family = "wasm"))]
            runtime_dir: PathBuf::new(),
            #[cfg(not(target_family = "wasm"))]
            attached_ipc_client: None,
            #[cfg(not(target_family = "wasm"))]
            poll: super::daemon_poll::DaemonPoll::default(),
            #[cfg(not(target_family = "wasm"))]
            obs_ws_client: None,
            #[cfg(not(target_family = "wasm"))]
            obs_connection_state: ObsConnectionState::Disabled,
            obs_warnings,
            runtime,
            #[cfg(not(target_family = "wasm"))]
            io_driver: None,
            #[cfg(not(target_family = "wasm"))]
            monitor_switch_rx: None,
            #[cfg(not(target_family = "wasm"))]
            monitor_switch_pending_restart: false,
            #[cfg(not(target_family = "wasm"))]
            io_stall_monitor: voxid::io::IoStallMonitor::new(0, 0, Instant::now()),
            #[cfg(not(target_family = "wasm"))]
            pending_buffer_switch: None,
            #[cfg(not(target_family = "wasm"))]
            attached_wf_tx: None,
            #[cfg(not(target_family = "wasm"))]
            attached_wf_rx: None,
            #[cfg(not(target_family = "wasm"))]
            telemetry_reader: None,
            #[cfg(not(target_family = "wasm"))]
            attached_telemetry_epoch: 0,
            #[cfg(not(target_family = "wasm"))]
            attached_telemetry_seq: 0,
            #[cfg(not(target_family = "wasm"))]
            attached_telemetry_poll_enabled: false,
            #[cfg(not(target_family = "wasm"))]
            last_telemetry_poll_at: None,
            config_revision: 0,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
            catalog_overridden: false,
            platform: Platform::Other,
            hal_dir: PathBuf::from(HAL_PLUGIN_DIR),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            #[cfg(not(target_family = "wasm"))]
            windows_probe,
            profiles: Vec::new(),
            config_profiles: Vec::new(),
            backend_warnings: Vec::new(),
            notices: Vec::new(),
            recent_io_warnings: std::collections::VecDeque::new(),
            #[cfg(not(target_family = "wasm"))]
            last_attached_status: std::sync::Mutex::new(None),
            #[cfg(not(target_family = "wasm"))]
            last_attached_io_diagnostics: None,
            #[cfg(not(target_family = "wasm"))]
            io_diagnostics_unavailable_over_ipc: false,
            #[cfg(not(target_family = "wasm"))]
            seen_daemon_warnings: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            observed_recording: None,
            #[cfg(not(target_family = "wasm"))]
            last_recording_poll: None,
            structural_graph_swap_count: 0,
            #[cfg(not(target_family = "wasm"))]
            preview: super::preview::PreviewClient::default(),
            #[cfg(not(target_family = "wasm"))]
            test_daemon: None,
        })
    }
}
