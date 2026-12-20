//! `startup` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;

#[cfg(all(unix, not(target_family = "wasm")))]
pub type DaemonSpawnerFn = fn(&Path, &Path) -> Result<(), EngineError>;

/// Policy controlling how `voxid-gui` attaches to or starts the audio daemon (ADR 0162).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DaemonAttachPolicy {
    /// Default: attach to running daemon, or auto-start user daemon if not running.
    #[default]
    AttachOrAutoStart,
    /// Attach or auto-start, falling back to `EmbeddedInGui` only if auto-start fails.
    AttachOrAutoStartWithFallback,
    /// Force in-process `EmbeddedInGui` mode (CLI `--embedded` / tests).
    EmbeddedOnly,
}

/// Resolves the [`DaemonAttachPolicy`] from CLI flags and `VOXID_EMBEDDED`.
#[must_use]
pub fn resolve_daemon_attach_policy(
    embedded_flag: bool,
    allow_embedded_fallback: bool,
    env_embedded: Option<&str>,
) -> DaemonAttachPolicy {
    let env_is_embedded = env_embedded.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    });
    if embedded_flag || env_is_embedded {
        DaemonAttachPolicy::EmbeddedOnly
    } else if allow_embedded_fallback {
        DaemonAttachPolicy::AttachOrAutoStartWithFallback
    } else {
        DaemonAttachPolicy::AttachOrAutoStart
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) struct AttachedDaemonInfo {
    config: VoxidConfig,
    config_revision: u64,
    telemetry_reader: Option<voxid::engine::TelemetryShmReader>,
    poll_enabled: bool,
    client: PersistentIpcClient,
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(crate) struct PreparedUnixEmbeddedBridge {
    core: BridgeCore,
    profiles: Vec<VoiceProfileConfig>,
    config_profiles: Vec<ConfigProfile>,
    socket_path: PathBuf,
    lock: RuntimeLock,
    ipc_server: IpcServer,
    local_bridge: Option<LocalBridgeServer>,
    obs_ws_client: Option<ObsWebSocketClient>,
    obs_connection_state: ObsConnectionState,
    io_driver: voxid::io::PlatformAudioIoDriver,
    virtual_shm_arena: Option<Arc<voxid::backend::ShmArena>>,
    #[cfg(target_os = "linux")]
    virtual_ring_arena: Option<Arc<voxid::backend::VirtualRingArena>>,
    initial_generation: u64,
    initial_callbacks: u64,
    config_watcher: Option<notify::RecommendedWatcher>,
    config_watch_rx: Option<std::sync::mpsc::Receiver<ConfigWatchEvent>>,
    backend_warnings: Vec<String>,
}

#[cfg(target_os = "windows")]
pub(crate) struct PreparedWindowsBridge {
    core: BridgeCore,
    profiles: Vec<VoiceProfileConfig>,
    config_profiles: Vec<ConfigProfile>,
    windows_io_driver: voxid::io::PlatformAudioIoDriver,
    windows_shm_arena: Option<Arc<voxid::backend::WindowsShmArena>>,
    config_watcher: Option<notify::RecommendedWatcher>,
    config_watch_rx: Option<std::sync::mpsc::Receiver<ConfigWatchEvent>>,
    backend_warnings: Vec<String>,
}

/// `Send` startup payload produced on a background thread and assembled into a
/// [`GuiEngineBridge`] on the UI thread (root ADR 0218).
#[cfg(not(target_family = "wasm"))]
pub(crate) enum PreparedBridgeReinit {
    #[cfg(all(unix, not(target_family = "wasm")))]
    Attached {
        config_path: PathBuf,
        socket_path: PathBuf,
        info: Box<AttachedDaemonInfo>,
    },
    #[cfg(all(unix, not(target_family = "wasm")))]
    Embedded(Box<PreparedUnixEmbeddedBridge>),
    #[cfg(target_os = "windows")]
    Windows(Box<PreparedWindowsBridge>),
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) fn try_attach_daemon(
    socket_path: &Path,
    allow_legacy_mock: bool,
    fallback_config: &VoxidConfig,
) -> Result<Option<AttachedDaemonInfo>, EngineError> {
    let mut client = PersistentIpcClient::new(socket_path.to_path_buf())
        .with_legacy_mock_fallback(allow_legacy_mock);
    match client.connect_and_hello() {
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
        Err(EngineError::NotRunning) => Ok(None),
        Err(err) => Err(err),
        Ok(_) => Err(EngineError::Ipc(
            "unexpected IPC response to Hello handshake".to_string(),
        )),
    }
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) fn spawn_default_detached_daemon(
    config_path: &Path,
    runtime_dir: &Path,
) -> Result<(), EngineError> {
    use std::os::unix::process::CommandExt;

    let candidates = voxid_cli_candidates();

    let mut last_err = None;
    for bin in candidates {
        let mut cmd = std::process::Command::new(&bin);
        apply_windows_no_window(&mut cmd);
        cmd.arg("--config")
            .arg(config_path)
            .arg("run")
            .arg("--foreground")
            .env("VOXID_RUNTIME_DIR", runtime_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // SAFETY: `setsid` is async-signal-safe and detaches the child daemon.
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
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

impl GuiEngineBridge {
    /// Starts `voxid-gui` on native Unix: loads `config.toml`, attaches to an existing
    /// `engine.sock` if responsive (`AttachedClient`), or starts an in-process runtime
    /// with `engine.lock` + `engine.sock` (`EmbeddedInGui`).
    ///
    /// Refuses to fall back on `protocol_mismatch` (ADR 0162 `I2`/`I5`).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn startup(config_path: PathBuf, runtime_dir: PathBuf) -> Result<Self, EngineError> {
        Self::startup_inner(config_path, runtime_dir, false)
    }

    /// Starts `voxid-gui` on native Unix using `policy` (`AttachOrAutoStart`,
    /// `AttachOrAutoStartWithFallback`, or `EmbeddedOnly`) (ADR 0162).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn startup_with_policy(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        policy: DaemonAttachPolicy,
    ) -> Result<Self, EngineError> {
        Self::startup_with_policy_and_spawner(
            config_path,
            runtime_dir,
            policy,
            Duration::from_secs(5),
            spawn_default_detached_daemon,
        )
    }

    /// Starts `voxid-gui` with an explicit [`DaemonAttachPolicy`] and daemon
    /// auto-start callback (used by ADR 0162 integration tests).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn startup_with_policy_and_spawner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        policy: DaemonAttachPolicy,
        autostart_timeout: Duration,
        spawn_daemon: impl FnOnce(&Path, &Path) -> Result<(), EngineError>,
    ) -> Result<Self, EngineError> {
        let prepared = Self::prepare_with_policy_and_spawner_inner(
            config_path,
            runtime_dir,
            policy,
            autostart_timeout,
            false,
            spawn_daemon,
        )?;
        Ok(Self::finish_reinit(prepared))
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(crate) fn startup_with_policy_and_spawner_isolated_for_test(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        policy: DaemonAttachPolicy,
        autostart_timeout: Duration,
        spawn_daemon: Option<DaemonSpawnerFn>,
    ) -> Result<Self, EngineError> {
        let prepared = Self::prepare_reinit_with_policy_and_spawner(
            config_path,
            runtime_dir,
            policy,
            autostart_timeout,
            true,
            spawn_daemon,
        )?;
        Ok(Self::finish_reinit(prepared))
    }

    /// Prepares a `Send` bridge startup payload with explicit policy, optional
    /// spawner, and SHM isolation control (root ADR 0218, root ADR 0220).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(crate) fn prepare_reinit_with_policy_and_spawner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        policy: DaemonAttachPolicy,
        autostart_timeout: Duration,
        isolate_shm: bool,
        spawn_daemon: Option<DaemonSpawnerFn>,
    ) -> Result<PreparedBridgeReinit, EngineError> {
        match spawn_daemon {
            Some(spawner) => Self::prepare_with_policy_and_spawner_inner(
                config_path,
                runtime_dir,
                policy,
                autostart_timeout,
                isolate_shm,
                spawner,
            ),
            None => Self::prepare_with_policy_and_spawner_inner(
                config_path,
                runtime_dir,
                policy,
                autostart_timeout,
                isolate_shm,
                spawn_default_detached_daemon,
            ),
        }
    }

    /// Prepares a `Send` bridge startup payload using the default startup path (root ADR 0218).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(crate) fn prepare_reinit(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        explicit_isolated_shm: bool,
    ) -> Result<PreparedBridgeReinit, EngineError> {
        Self::prepare_inner(config_path, runtime_dir, explicit_isolated_shm)
    }

    /// Finishes assembling a [`GuiEngineBridge`] on the UI thread from a `Send`
    /// [`PreparedBridgeReinit`] payload produced on a worker thread (root ADR 0218).
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn finish_reinit(prepared: PreparedBridgeReinit) -> Self {
        match prepared {
            #[cfg(all(unix, not(target_family = "wasm")))]
            PreparedBridgeReinit::Attached {
                config_path,
                socket_path,
                info,
            } => Self::new_attached(config_path, socket_path, *info),
            #[cfg(all(unix, not(target_family = "wasm")))]
            PreparedBridgeReinit::Embedded(embedded) => Self::finish_embedded_inner(*embedded),
            #[cfg(target_os = "windows")]
            PreparedBridgeReinit::Windows(win) => Self::finish_windows_startup(*win),
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn prepare_with_policy_and_spawner_inner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        policy: DaemonAttachPolicy,
        autostart_timeout: Duration,
        isolate_shm: bool,
        spawn_daemon: impl FnOnce(&Path, &Path) -> Result<(), EngineError>,
    ) -> Result<PreparedBridgeReinit, EngineError> {
        let loaded = vfs::load_config(&config_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let config_exists = loaded.is_some();
        let config = loaded.unwrap_or_default().normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let socket_path = socket_file_path(&runtime_dir);
        match policy {
            DaemonAttachPolicy::EmbeddedOnly => {
                Self::prepare_embedded_inner(config_path, runtime_dir, config, isolate_shm)
                    .map(|p| PreparedBridgeReinit::Embedded(Box::new(p)))
            }
            DaemonAttachPolicy::AttachOrAutoStart
            | DaemonAttachPolicy::AttachOrAutoStartWithFallback => {
                match try_attach_daemon(&socket_path, false, &config)? {
                    Some(info) => Ok(PreparedBridgeReinit::Attached {
                        config_path,
                        socket_path,
                        info: Box::new(info),
                    }),
                    None if !config_exists => {
                        // Never auto-create config.toml or spawn a daemon against a missing path (root ADR 0218).
                        Self::prepare_embedded_inner(config_path, runtime_dir, config, isolate_shm)
                            .map(|p| PreparedBridgeReinit::Embedded(Box::new(p)))
                    }
                    None => {
                        // Avoid spawning a duplicate daemon if another process already holds engine.lock (root ADR 0220).
                        let spawn_res = if voxid::engine::is_runtime_lock_held(&runtime_dir) {
                            Ok(())
                        } else {
                            spawn_daemon(&config_path, &runtime_dir)
                        };
                        let waited = spawn_res.and_then(|()| {
                            let deadline = Instant::now() + autostart_timeout;
                            loop {
                                match try_attach_daemon(&socket_path, false, &config) {
                                    Ok(Some(info)) => return Ok(info),
                                    Ok(None) if Instant::now() < deadline => {
                                        std::thread::sleep(Duration::from_millis(25));
                                    }
                                    Ok(None) => {
                                        if voxid::engine::is_runtime_lock_held(&runtime_dir) {
                                            return Err(EngineError::AlreadyRunning);
                                        }
                                        return Err(EngineError::NotRunning);
                                    }
                                    Err(err) => return Err(err),
                                }
                            }
                        });
                        match waited {
                            Ok(info) => Ok(PreparedBridgeReinit::Attached {
                                config_path,
                                socket_path,
                                info: Box::new(info),
                            }),
                            Err(err @ EngineError::ProtocolMismatch { .. }) => Err(err),
                            Err(err @ EngineError::AlreadyRunning) => Err(err),
                            Err(err) => {
                                if policy == DaemonAttachPolicy::AttachOrAutoStartWithFallback {
                                    Self::prepare_embedded_inner(
                                        config_path,
                                        runtime_dir,
                                        config,
                                        isolate_shm,
                                    )
                                    .map(|p| PreparedBridgeReinit::Embedded(Box::new(p)))
                                } else {
                                    Err(err)
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Starts `voxid-gui` on native Unix with explicit file-backed SHM isolation under
    /// `runtime_dir/voxid-shm-v1` for integration tests compiled without `cfg(test)` (ADR 0145).
    #[cfg(all(unix, not(target_family = "wasm")))]
    pub fn startup_for_test(
        config_path: PathBuf,
        runtime_dir: PathBuf,
    ) -> Result<Self, EngineError> {
        Self::startup_inner(config_path, runtime_dir, true)
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn new_attached(
        config_path: PathBuf,
        socket_path: PathBuf,
        info: AttachedDaemonInfo,
    ) -> Self {
        let profiles = vfs::list_profiles(&config_path).unwrap_or_default();
        let config_profiles = vfs::list_config_profiles(&config_path).unwrap_or_default();
        let (wf_tx, wf_rx) = WaveformRing::new(voxid::ui_state::WAVEFORM_RING_CAPACITY);
        let (config_watcher, config_watch_rx) = start_config_watcher(&config_path);
        let attached_telemetry_epoch = info
            .telemetry_reader
            .as_ref()
            .map_or(0, voxid::engine::TelemetryShmReader::last_epoch);
        let runtime_dir = socket_path.parent().unwrap_or_else(|| Path::new("."));
        let initial_pid = read_daemon_lock_pid(runtime_dir);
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
        } = platform::unix::default_providers();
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
            #[cfg(all(test, unix, not(target_family = "wasm")))]
            attached_request_count: std::sync::atomic::AtomicUsize::new(0),
            last_written_toml,
            config_watcher,
            config_watch_rx,
            pending_config_reload_at: None,
            shut_down,
            socket_path,
            _lock: None,
            ipc_server: None,
            attached_ipc_client: Some(std::sync::Mutex::new(info.client)),
            local_bridge: None,
            obs_ws_client: None,
            obs_connection_state: ObsConnectionState::Disabled,
            obs_warnings,
            runtime,
            io_driver: None,
            virtual_shm_arena: None,
            #[cfg(target_os = "linux")]
            virtual_ring_arena: None,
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
            platform: Platform::current(),
            hal_dir: PathBuf::from(HAL_PLUGIN_DIR),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
            profiles,
            config_profiles,
            backend_warnings: Vec::new(),
            recent_io_warnings: std::collections::VecDeque::new(),
            last_attached_status: std::sync::Mutex::new(None),
            last_attached_io_diagnostics: None,
            io_diagnostics_unavailable_over_ipc: false,
            ipc_recording_dirty: false,
            structural_graph_swap_count: 0,
        };
        if let Ok(IpcResponse::Status(status)) = bridge.send_attached_request(&IpcRequest::Status)
            && let Ok(mut guard) = bridge.last_attached_status.lock()
        {
            *guard = Some(status);
        }
        bridge.refresh_io_diagnostics();
        bridge
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn startup_inner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        explicit_isolated_shm: bool,
    ) -> Result<Self, EngineError> {
        let prepared = Self::prepare_inner(config_path, runtime_dir, explicit_isolated_shm)?;
        Ok(Self::finish_reinit(prepared))
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn prepare_inner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        explicit_isolated_shm: bool,
    ) -> Result<PreparedBridgeReinit, EngineError> {
        let loaded = vfs::load_config(&config_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let config = loaded.unwrap_or_default().normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let socket_path = socket_file_path(&runtime_dir);
        if let Some(info) = try_attach_daemon(&socket_path, true, &config)? {
            return Ok(PreparedBridgeReinit::Attached {
                config_path,
                socket_path,
                info: Box::new(info),
            });
        }

        Self::prepare_embedded_inner(config_path, runtime_dir, config, explicit_isolated_shm)
            .map(|p| PreparedBridgeReinit::Embedded(Box::new(p)))
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn prepare_embedded_inner(
        config_path: PathBuf,
        runtime_dir: PathBuf,
        config: VoxidConfig,
        explicit_isolated_shm: bool,
    ) -> Result<PreparedUnixEmbeddedBridge, EngineError> {
        let profiles = vfs::list_profiles(&config_path).unwrap_or_default();
        let config_profiles = vfs::list_config_profiles(&config_path).unwrap_or_default();
        let socket_path = socket_file_path(&runtime_dir);

        let lock = RuntimeLock::acquire(&runtime_dir)?;
        let ipc_server = IpcServer::bind(&socket_path)?;
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::EmbeddedInGui)?;
        let mut backend_warnings = Vec::new();
        #[allow(unused_mut)]
        let mut virtual_shm_arena: Option<Arc<voxid::backend::ShmArena>> = None;
        #[cfg(target_os = "macos")]
        {
            let env_shm_file = std::env::var_os("VOXID_TEST_SHM_FILE");
            let shm_result = match resolve_shm_open_target(
                &runtime_dir,
                cfg!(test),
                explicit_isolated_shm,
                env_shm_file.as_deref(),
            ) {
                ShmOpenTarget::IsolatedFile(path) => {
                    voxid::backend::MacOsShmAudioBackend::open_file(path)
                }
                ShmOpenTarget::Default => voxid::backend::MacOsShmAudioBackend::open_default(),
            };
            match shm_result {
                Ok(backend) => {
                    virtual_shm_arena = Some(backend.shared_arena());
                    runtime.attach_virtual_backend(Box::new(backend));
                    backend_warnings.extend(runtime.take_backend_warnings());
                }
                Err(err) => {
                    backend_warnings
                        .push(format!("virtual audio SHM backend attach failed: {err}"));
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = explicit_isolated_shm;
        #[cfg(target_os = "linux")]
        let (virtual_ring_arena, virtual_device_ids) = {
            let (backend, warning) = voxid_pipewire::linux::PipeWireBackend::open_default();
            let arena = backend.virtual_ring_arena();
            if let Some(w) = warning {
                backend_warnings.push(w);
            }
            runtime.attach_virtual_backend(Box::new(backend));
            backend_warnings.extend(runtime.take_backend_warnings());
            (Some(arena), runtime.virtual_backend_device_ids().clone())
        };
        // Populate `runtime.file_source_faults` for DEGRADED diagnosis without
        // polluting `VoxidApp::last_error` with startup warnings (ADR 0197).
        let _ = runtime.load_file_sources(&voxid::file_source::SymphoniaAudioDecoder);
        let mut io_driver = new_io_driver_with_shm(
            config.audio.buffer_frames as usize,
            virtual_shm_arena.as_ref(),
            #[cfg(target_os = "linux")]
            virtual_ring_arena.as_ref(),
            #[cfg(target_os = "linux")]
            &virtual_device_ids,
        );
        if let Some(graph) = runtime.take_graph()
            && let Some(unrecovered) = start_driver_with_fallback(
                &mut io_driver,
                graph,
                &config,
                "audio driver startup",
                &mut backend_warnings,
            )
        {
            runtime.restore_graph(unrecovered);
        }

        let local_bridge = if config.local_bridge.enabled {
            LocalBridgeServer::start_with_token(
                config.local_bridge.port,
                config.local_bridge.auth_token.as_deref(),
            )
            .ok()
        } else {
            None
        };

        let (obs_ws_client, obs_connection_state, initial_obs_warnings) =
            if config.obs_websocket.enabled {
                match ObsWebSocketClient::start(&config.obs_websocket) {
                    Ok(Some(client)) => {
                        let st = client.state();
                        (Some(client), st, Vec::new())
                    }
                    Ok(None) => (None, ObsConnectionState::Disabled, Vec::new()),
                    Err(err) => (
                        None,
                        ObsConnectionState::Disconnected,
                        vec![err.to_string()],
                    ),
                }
            } else {
                (None, ObsConnectionState::Disabled, Vec::new())
            };

        #[cfg(target_os = "macos")]
        voxid::io_macos::ensure_service_restarted_listener_registered();
        let initial_callbacks = voxid::io::AudioIoDriver::stats(&io_driver).callbacks_processed;
        let initial_generation = current_coreaudio_restart_generation();
        let (config_watcher, config_watch_rx) = start_config_watcher(&config_path);
        let core = BridgeCore::new(
            RuntimeMode::EmbeddedInGui,
            crate::tray::DaemonLifecycleState::Embedded,
            config_path,
            config,
            Some(runtime),
        )
        .with_obs_warnings(initial_obs_warnings);
        Ok(PreparedUnixEmbeddedBridge {
            core,
            profiles,
            config_profiles,
            socket_path,
            lock,
            ipc_server,
            local_bridge,
            obs_ws_client,
            obs_connection_state,
            io_driver,
            virtual_shm_arena,
            #[cfg(target_os = "linux")]
            virtual_ring_arena,
            initial_generation,
            initial_callbacks,
            config_watcher,
            config_watch_rx,
            backend_warnings,
        })
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
    fn finish_embedded_inner(prepared: PreparedUnixEmbeddedBridge) -> Self {
        let PreparedUnixEmbeddedBridge {
            core:
                BridgeCore {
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
                },
            profiles,
            config_profiles,
            socket_path,
            lock,
            ipc_server,
            local_bridge,
            obs_ws_client,
            obs_connection_state,
            io_driver,
            virtual_shm_arena,
            #[cfg(target_os = "linux")]
            virtual_ring_arena,
            initial_generation,
            initial_callbacks,
            config_watcher,
            config_watch_rx,
            backend_warnings,
        } = prepared;
        let platform::PlatformProviders {
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
        } = platform::unix::default_providers();
        #[cfg_attr(any(target_os = "macos", target_os = "linux"), allow(unused_mut))]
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
            #[cfg(all(test, unix, not(target_family = "wasm")))]
            attached_request_count: std::sync::atomic::AtomicUsize::new(0),
            last_written_toml,
            config_watcher,
            config_watch_rx,
            pending_config_reload_at: None,
            shut_down,
            socket_path,
            _lock: Some(lock),
            ipc_server: Some(ipc_server),
            attached_ipc_client: None,
            local_bridge,
            obs_ws_client,
            obs_connection_state,
            obs_warnings,
            runtime,
            io_driver: Some(io_driver),
            virtual_shm_arena,
            #[cfg(target_os = "linux")]
            virtual_ring_arena,
            monitor_switch_rx: None,
            monitor_switch_pending_restart: false,
            io_stall_monitor: voxid::io::IoStallMonitor::new(
                initial_generation,
                initial_callbacks,
                Instant::now(),
            ),
            pending_buffer_switch: None,
            attached_wf_tx: None,
            attached_wf_rx: None,
            telemetry_reader: None,
            attached_telemetry_epoch: 0,
            attached_telemetry_seq: 0,
            attached_telemetry_poll_enabled: false,
            last_telemetry_poll_at: None,
            config_revision: 0,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
            platform: Platform::current(),
            hal_dir: PathBuf::from(HAL_PLUGIN_DIR),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
            profiles,
            config_profiles,
            backend_warnings,
            recent_io_warnings: std::collections::VecDeque::new(),
            last_attached_status: std::sync::Mutex::new(None),
            last_attached_io_diagnostics: None,
            io_diagnostics_unavailable_over_ipc: false,
            ipc_recording_dirty: false,
            structural_graph_swap_count: 0,
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        bridge.attach_default_virtual_backend();
        bridge
    }

    /// Starts `voxid-gui` on Windows in `EmbeddedInGui` mode, loading `config.toml`
    /// and attaching [`voxid::backend::WindowsVirtualAudioBackend`].
    #[cfg(target_os = "windows")]
    pub fn startup(config_path: PathBuf, runtime_dir: PathBuf) -> Result<Self, EngineError> {
        let prepared = Self::prepare_reinit(config_path, runtime_dir, false)?;
        Ok(Self::finish_reinit(prepared))
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn prepare_reinit(
        config_path: PathBuf,
        _runtime_dir: PathBuf,
        _explicit_isolated_shm: bool,
    ) -> Result<PreparedBridgeReinit, EngineError> {
        let loaded = vfs::load_config(&config_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let config = loaded.unwrap_or_default().normalized();
        config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let profiles = vfs::list_profiles(&config_path).unwrap_or_default();
        let config_profiles = vfs::list_config_profiles(&config_path).unwrap_or_default();
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::EmbeddedInGui)?;
        let mut backend_warnings = Vec::new();
        let (backend, win_warn) = voxid::backend::WindowsVirtualAudioBackend::open_default();
        if let Some(w) = win_warn {
            backend_warnings.push(w);
        }
        let windows_shm_arena = backend.shared_arena();
        runtime.attach_virtual_backend(Box::new(backend));
        backend_warnings.extend(runtime.take_backend_warnings());
        let shared_arena = windows_shm_arena
            .as_ref()
            .map(|arena| voxid::backend::SharedShmArena::Windows(Arc::clone(arena)));
        let mut windows_io_driver = new_io_driver_with_shared_shm(
            config.audio.buffer_frames as usize,
            shared_arena.as_ref(),
        );
        if let Some(graph) = runtime.take_graph()
            && let Some(unrecovered) = start_driver_with_fallback(
                &mut windows_io_driver,
                graph,
                &config,
                "Windows audio driver startup",
                &mut backend_warnings,
            )
        {
            runtime.restore_graph(unrecovered);
        }
        let (config_watcher, config_watch_rx) = start_config_watcher(&config_path);
        let core = BridgeCore::new(
            RuntimeMode::EmbeddedInGui,
            crate::tray::DaemonLifecycleState::Embedded,
            config_path,
            config,
            Some(runtime),
        );
        Ok(PreparedBridgeReinit::Windows(Box::new(
            PreparedWindowsBridge {
                core,
                profiles,
                config_profiles,
                windows_io_driver,
                windows_shm_arena,
                config_watcher,
                config_watch_rx,
                backend_warnings,
            },
        )))
    }

    #[cfg(target_os = "windows")]
    fn finish_windows_startup(prepared: PreparedWindowsBridge) -> Self {
        let PreparedWindowsBridge {
            core:
                BridgeCore {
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
                },
            profiles,
            config_profiles,
            windows_io_driver,
            windows_shm_arena,
            config_watcher,
            config_watch_rx,
            backend_warnings,
        } = prepared;
        let platform::PlatformProviders {
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
        } = platform::windows::default_providers();
        Self {
            mode,
            daemon_lifecycle_state,
            config_path,
            config,
            pending_save,
            last_dirty_at: None,
            config_save_count,
            #[cfg(test)]
            structural_rebuilds: 0,
            last_written_toml,
            config_watcher,
            config_watch_rx,
            pending_config_reload_at: None,
            shut_down,
            config_revision: 0,
            runtime,
            windows_io_driver: Some(windows_io_driver),
            windows_shm_arena,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
            platform: Platform::current(),
            hal_dir: PathBuf::new(),
            mic_provider,
            sys_audio_provider,
            driver_installer,
            settings_opener,
            log_opener,
            windows_probe,
            profiles,
            config_profiles,
            backend_warnings,
            recent_io_warnings: std::collections::VecDeque::new(),
            obs_warnings,
            ipc_recording_dirty: false,
            structural_graph_swap_count: 0,
        }
    }

    /// Test-friendly alias for [`Self::startup`] on Windows.
    #[cfg(target_os = "windows")]
    pub fn startup_for_test(
        config_path: PathBuf,
        runtime_dir: PathBuf,
    ) -> Result<Self, EngineError> {
        Self::startup(config_path, runtime_dir)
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
            #[cfg(all(unix, not(target_family = "wasm")))]
            daemon_restart_rx: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            daemon_restart_controller: Arc::new(std::sync::Mutex::new(CliDaemonRestartController)),
            config_path,
            config,
            pending_save,
            #[cfg(not(target_family = "wasm"))]
            last_dirty_at: None,
            config_save_count,
            #[cfg(test)]
            structural_rebuilds: 0,
            #[cfg(all(test, unix, not(target_family = "wasm")))]
            attached_request_count: std::sync::atomic::AtomicUsize::new(0),
            last_written_toml,
            #[cfg(not(target_family = "wasm"))]
            config_watcher: None,
            #[cfg(not(target_family = "wasm"))]
            config_watch_rx: None,
            #[cfg(not(target_family = "wasm"))]
            pending_config_reload_at: None,
            shut_down,
            #[cfg(all(unix, not(target_family = "wasm")))]
            socket_path: PathBuf::new(),
            #[cfg(all(unix, not(target_family = "wasm")))]
            _lock: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            ipc_server: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_ipc_client: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            local_bridge: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            obs_ws_client: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            obs_connection_state: ObsConnectionState::Disabled,
            obs_warnings,
            runtime,
            #[cfg(all(unix, not(target_family = "wasm")))]
            io_driver: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            virtual_shm_arena: None,
            #[cfg(target_os = "linux")]
            virtual_ring_arena: None,
            #[cfg(target_os = "windows")]
            windows_io_driver: None,
            #[cfg(target_os = "windows")]
            windows_shm_arena: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            monitor_switch_rx: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            monitor_switch_pending_restart: false,
            #[cfg(all(unix, not(target_family = "wasm")))]
            io_stall_monitor: voxid::io::IoStallMonitor::new(0, 0, Instant::now()),
            #[cfg(all(unix, not(target_family = "wasm")))]
            pending_buffer_switch: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_wf_tx: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_wf_rx: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            telemetry_reader: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_telemetry_epoch: 0,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_telemetry_seq: 0,
            #[cfg(all(unix, not(target_family = "wasm")))]
            attached_telemetry_poll_enabled: false,
            #[cfg(all(unix, not(target_family = "wasm")))]
            last_telemetry_poll_at: None,
            config_revision: 0,
            catalog: Box::new(NativeAudioSourceCatalog::new()),
            last_catalog: None,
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
            recent_io_warnings: std::collections::VecDeque::new(),
            #[cfg(all(unix, not(target_family = "wasm")))]
            last_attached_status: std::sync::Mutex::new(None),
            #[cfg(all(unix, not(target_family = "wasm")))]
            last_attached_io_diagnostics: None,
            #[cfg(all(unix, not(target_family = "wasm")))]
            io_diagnostics_unavailable_over_ipc: false,
            ipc_recording_dirty: false,
            structural_graph_swap_count: 0,
        })
    }
}
