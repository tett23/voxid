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

/// Longest socket path that every Unix accepts: `sun_path` of macOS holds 104 bytes with the
/// final NUL.
#[cfg(unix)]
const MAX_SOCKET_PATH_LEN: usize = 103;

/// Length of `/var/folders/<2 characters>/<30 characters>/T/`, the temporary directory of macOS.
#[cfg(unix)]
const MACOS_TEMP_DIR_LEN: usize = 49;

/// Panics when macOS would reject the `engine.sock` of a test, so that such a test also fails
/// on Linux, whose temporary directory is shorter (root ADR 0258 I5).
#[cfg(unix)]
fn assert_socket_path_fits(runtime_dir: &Path, temp_dir: &Path) {
    let socket = voxid::engine::socket_file_path(runtime_dir);
    let len = socket
        .strip_prefix(temp_dir)
        .map_or(socket.as_os_str().len(), |rest| {
            MACOS_TEMP_DIR_LEN + rest.as_os_str().len()
        });
    assert!(
        len <= MAX_SOCKET_PATH_LEN,
        "{} is {len} bytes long on macOS, which accepts {MAX_SOCKET_PATH_LEN}; \
         use a shorter directory name",
        socket.display()
    );
}

#[cfg(not(target_family = "wasm"))]
pub(crate) struct AttachedDaemonInfo {
    config: VoxidConfig,
    config_revision: u64,
    telemetry_reader: Option<voxid::engine::TelemetryShmReader>,
    poll_enabled: bool,
    /// `None` when the daemon did not answer the request for it (root ADR 0253 section 1).
    status: Option<AudioEngineStatus>,
    io_diagnostics: Option<voxid::engine::IoDiagnosticsSnapshot>,
    catalog: Option<CatalogSnapshot>,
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
    /// The items of the decks, and what moving them has to tell (root ADR 0262).
    items: voxid::player::config::PlayerConfig,
    notices: Vec<String>,
    /// Starts the player when it is needed. Tests start none.
    starts_player: bool,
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
    player: Option<TestPlayer>,
}

/// Player that a test runs on a thread of its own process (root ADR 0262). Dropping it ends it.
#[cfg(not(target_family = "wasm"))]
pub struct TestPlayer {
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<(), EngineError>>>,
}

#[cfg(not(target_family = "wasm"))]
impl TestPlayer {
    /// Starts a player for the files next to `config_path`, and waits until it answers.
    pub fn start(config_path: &Path, runtime_dir: &Path) -> Result<Self, EngineError> {
        let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let options = voxid::player::service::PlayerOptions {
            config_path: config_path.to_path_buf(),
            runtime_dir: runtime_dir.to_path_buf(),
            wait_for_lock: false,
            decoder: Arc::new(voxid::file_source::SymphoniaAudioDecoder),
            clip_locks: None,
        };
        let thread = std::thread::Builder::new()
            .name("voxid-test-player".to_string())
            .spawn({
                let stop_flag = Arc::clone(&stop_flag);
                move || voxid::player::service::run(options, &stop_flag)
            })
            .map_err(|err| EngineError::Ipc(err.to_string()))?;
        let mut player = Self {
            stop_flag,
            thread: Some(thread),
        };
        let client = voxid::player::client::PlayerClient::new(config_path, runtime_dir);
        let deadline = Instant::now() + TEST_DAEMON_READY_TIMEOUT;
        while client.status(Duration::from_secs(5)).is_err() {
            if player.thread.as_ref().is_some_and(|t| t.is_finished()) {
                let end = player.thread.take().map(std::thread::JoinHandle::join);
                return Err(EngineError::Ipc(format!("test player ended: {end:?}")));
            }
            if Instant::now() >= deadline {
                return Err(EngineError::NotRunning);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(player)
    }
}

#[cfg(not(target_family = "wasm"))]
impl Drop for TestPlayer {
    fn drop(&mut self) {
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl TestDaemon {
    /// Starts a daemon for `config_path` whose lock, endpoint, telemetry, log,
    /// and virtual-device SHM all live under `runtime_dir`, and waits until it
    /// answers `Hello`. A missing `config.toml` starts with the defaults.
    ///
    /// # Panics
    ///
    /// On Unix, when the path of `engine.sock` would be too long on macOS.
    pub fn start(config_path: &Path, runtime_dir: &Path) -> Result<Self, EngineError> {
        #[cfg(unix)]
        assert_socket_path_fits(runtime_dir, &std::env::temp_dir());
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
            process_taps: false,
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
            player: None,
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
        self.player = None;
        self.stop_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Daemon that has answered `Hello`, on the connection that asked for it.
#[cfg(not(target_family = "wasm"))]
struct GreetedDaemon {
    client: PersistentIpcClient,
    config_revision: u64,
    telemetry_shm_name: Option<String>,
    /// Test mock server that only answers Status/GetConfig.
    is_legacy_mock: bool,
}

/// Connects to the daemon and sends `Hello` once.
#[cfg(not(target_family = "wasm"))]
fn greet_daemon(
    endpoint: &IpcEndpoint,
    allow_legacy_mock: bool,
) -> Result<GreetedDaemon, HelloFailure> {
    let mut client =
        PersistentIpcClient::new(endpoint).with_legacy_mock_fallback(allow_legacy_mock);
    let is_legacy_mock = match client.try_hello()? {
        IpcResponse::Hello {
            protocol_version,
            telemetry_shm_name,
            config_revision,
            ..
        } => {
            if protocol_version != voxid::engine::IPC_PROTOCOL_VERSION {
                return Err(HelloFailure::Rejected(EngineError::ProtocolMismatch {
                    expected: voxid::engine::IPC_PROTOCOL_VERSION,
                    actual: protocol_version,
                    message: format!(
                        "IPC protocol mismatch: client={}, daemon={protocol_version}",
                        voxid::engine::IPC_PROTOCOL_VERSION
                    ),
                }));
            }
            return Ok(GreetedDaemon {
                client,
                config_revision,
                telemetry_shm_name,
                is_legacy_mock: false,
            });
        }
        IpcResponse::Ok => allow_legacy_mock,
        IpcResponse::Error { code, .. } => allow_legacy_mock && code == "invalid_request",
        _ => false,
    };
    if !is_legacy_mock {
        return Err(HelloFailure::Rejected(EngineError::Ipc(
            "unexpected IPC response to Hello handshake".to_string(),
        )));
    }
    match client.send(&IpcRequest::Status) {
        Ok(IpcResponse::Status(status)) => Ok(GreetedDaemon {
            client,
            config_revision: status.config_revision,
            telemetry_shm_name: None,
            is_legacy_mock,
        }),
        _ => Err(HelloFailure::Unanswered(EngineError::NotRunning)),
    }
}

/// Reads the configuration of a daemon that has answered `Hello`, and then what the GUI shows
/// first, so that the UI thread does not have to ask for it (root ADR 0253 section 4). Only the
/// configuration is needed to attach. Asks nothing more once `is_stopped`.
#[cfg(not(target_family = "wasm"))]
fn read_attached_daemon(
    greeted: GreetedDaemon,
    fallback_config: &VoxidConfig,
    is_stopped: &dyn Fn() -> bool,
) -> Result<AttachedDaemonInfo, HelloFailure> {
    let GreetedDaemon {
        mut client,
        config_revision,
        telemetry_shm_name,
        is_legacy_mock,
    } = greeted;
    let config = match client.send(&IpcRequest::GetConfig) {
        Ok(IpcResponse::Config(remote)) => remote.normalized(),
        _ if is_legacy_mock => fallback_config.clone(),
        Ok(_) => {
            return Err(HelloFailure::Rejected(EngineError::Ipc(
                "unexpected IPC response to GetConfig".to_string(),
            )));
        }
        // The connection stays open only when an answer arrived that could not be decoded.
        Err(err)
            if client.is_connected() || matches!(err, EngineError::ProtocolMismatch { .. }) =>
        {
            return Err(HelloFailure::Rejected(err));
        }
        Err(err) => return Err(HelloFailure::Unanswered(err)),
    };
    let telemetry_reader = telemetry_shm_name
        .as_deref()
        .and_then(|spec| voxid::engine::TelemetryShmReader::open_from_spec(spec).ok());
    let poll_enabled = telemetry_reader.is_none() && !is_legacy_mock;
    let mut ask = |request: IpcRequest| {
        if is_stopped() {
            return None;
        }
        client.send(&request).ok()
    };
    let status = match ask(IpcRequest::Status) {
        Some(IpcResponse::Status(status)) => Some(status),
        _ => None,
    };
    let io_diagnostics = match ask(IpcRequest::IoDiagnostics) {
        Some(IpcResponse::IoDiagnostics(diagnostics)) => Some(diagnostics),
        _ => None,
    };
    let catalog = match ask(IpcRequest::CatalogList) {
        Some(IpcResponse::Catalog(catalog)) => Some(catalog),
        _ => None,
    };
    Ok(AttachedDaemonInfo {
        config,
        config_revision,
        telemetry_reader,
        poll_enabled,
        status,
        io_diagnostics,
        catalog,
        client,
    })
}

/// Asks the daemon for `Hello` and its configuration once. Returns `Ok(None)` when it did not
/// answer, so that the caller may ask again until its deadline (root ADR 0226 section 1).
#[cfg(not(target_family = "wasm"))]
fn try_attach_daemon(
    endpoint: &IpcEndpoint,
    fallback_config: &VoxidConfig,
) -> Result<Option<AttachedDaemonInfo>, EngineError> {
    match greet_daemon(endpoint, true) {
        Ok(greeted) => Ok(read_attached_daemon(greeted, fallback_config, &|| false).ok()),
        Err(HelloFailure::Unanswered(_)) => Ok(None),
        Err(HelloFailure::Rejected(err)) => Err(err),
    }
}

/// `config.toml` as it was before the daemon was asked for its configuration.
#[cfg(not(target_family = "wasm"))]
struct LoadedConfigFile {
    text: Option<String>,
    exists: bool,
    config: VoxidConfig,
    items: voxid::player::config::PlayerConfig,
    notices: Vec<String>,
    migration: Option<voxid::config::MigrationReport>,
}

/// Moves the items of the decks to `player.toml` when an older version has left some in
/// `config.toml` (root ADR 0262). When that fails, `config.toml` is only read.
#[cfg(not(target_family = "wasm"))]
fn move_items(config_path: &Path) -> (Option<voxid::player::config::PlayerConfig>, Vec<String>) {
    match voxid::player::migrate::migrate_files(config_path, vfs::CONFIG_LOCK_WAIT) {
        Ok(moved) => {
            let notices = moved.notices();
            (Some(moved.player), notices)
        }
        Err(err) => {
            let notice =
                format!("Could not move the audio files of the decks to player.toml: {err}");
            let known = voxid::player::config::load_player_config(config_path);
            (known.ok().flatten(), vec![notice])
        }
    }
}

#[cfg(not(target_family = "wasm"))]
impl LoadedConfigFile {
    fn read(config_path: &Path) -> Result<Self, EngineError> {
        let invalid = |message: String| EngineError::InvalidConfig(message);
        // An invalid file is reported below, and is not moved.
        let (items, notices) = move_items(config_path);
        let text = std::fs::read_to_string(config_path).ok();
        let loaded =
            vfs::load_config_with_report(config_path).map_err(|e| invalid(e.to_string()))?;
        let exists = loaded.is_some();
        let (config, migration) = loaded.unwrap_or_default();
        let config = config.normalized();
        config.validate().map_err(|e| invalid(e.to_string()))?;
        let mut items = items.unwrap_or_else(|| voxid::player::config::PlayerConfig {
            decks: voxid::player::config::DeckSet::from_config(&config),
            assets: config.assets.clone(),
            ..Default::default()
        });
        // After a failed move, the profile in use may be missing.
        if let Some(id) = &config.active_config_profile
            && items.decks_of(Some(id)).is_none()
        {
            items.profiles.push(voxid::player::config::PlayerProfile {
                id: id.clone(),
                decks: voxid::player::config::DeckSet::from_config(&config),
            });
        }
        Ok(Self {
            text,
            exists,
            config,
            items,
            notices,
            migration,
        })
    }

    fn into_prepared(
        self,
        config_path: PathBuf,
        runtime_dir: PathBuf,
        info: AttachedDaemonInfo,
    ) -> PreparedBridgeReinit {
        PreparedBridgeReinit {
            config_path,
            runtime_dir,
            info: Box::new(info),
            config_text: self.text,
            items: self.items,
            notices: self.notices,
            starts_player: false,
            migration: self.migration,
            test_daemon: None,
        }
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
        Self::prepare_reinit(config_path, runtime_dir, DAEMON_AUTOSTART_TIMEOUT, None)
            .map(Self::finish_reinit)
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
        let starts_player = spawn_daemon.is_none();
        let mut prepared = Self::prepare_with_spawner_inner(
            config_path,
            runtime_dir,
            autostart_timeout,
            spawn_daemon.unwrap_or(spawn_default_detached_daemon),
        )?;
        prepared.starts_player = starts_player;
        Ok(prepared)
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
            items,
            notices,
            starts_player,
            migration,
            test_daemon,
        } = prepared;
        let client = if starts_player {
            super::player_link::starting_client(&config_path, &runtime_dir)
        } else {
            voxid::player::client::PlayerClient::new(&config_path, &runtime_dir)
        };
        let mut bridge = Self::new_attached(config_path, runtime_dir, *info, test_daemon);
        bridge.config = BridgeConfig::split(bridge.config.take(), items.clone());
        bridge.player = Some(super::player_desk::PlayerDesk::new(client, items));
        bridge.notices.extend(notices);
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
        let file = LoadedConfigFile::read(&config_path)?;
        let endpoint = engine_endpoint(&runtime_dir);
        if let Some(info) = try_attach_daemon(&endpoint, &file.config)? {
            return Ok(file.into_prepared(config_path, runtime_dir, info));
        }
        // Avoid spawning a duplicate daemon if another process already holds engine.lock (root ADR 0220).
        if !voxid::engine::is_runtime_lock_held(&runtime_dir) {
            spawn_daemon(&config_path, &runtime_dir, file.exists)?;
        }
        let deadline = Instant::now() + autostart_timeout;
        loop {
            match try_attach_daemon(&endpoint, &file.config)? {
                Some(info) => return Ok(file.into_prepared(config_path, runtime_dir, info)),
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

    /// Attaches to a daemon that answers now. Starts none, and only sends requests that read
    /// (root ADR 0253 section 1). Ends early once `is_stopped`.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn prepare_auto_attach(
        config_path: &Path,
        runtime_dir: &Path,
        starts_player: bool,
        is_stopped: &dyn Fn() -> bool,
    ) -> Result<PreparedBridgeReinit, HelloFailure> {
        let greeted = greet_daemon(&engine_endpoint(runtime_dir), false)?;
        if is_stopped() {
            return Err(HelloFailure::Unanswered(EngineError::NotRunning));
        }
        let file = LoadedConfigFile::read(config_path).map_err(HelloFailure::Rejected)?;
        let info = read_attached_daemon(greeted, &file.config, is_stopped)?;
        let mut prepared =
            file.into_prepared(config_path.to_path_buf(), runtime_dir.to_path_buf(), info);
        prepared.starts_player = starts_player;
        Ok(prepared)
    }

    /// Starts a daemon and a player on threads of the test process with everything under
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
        let mut daemon = TestDaemon::start(&config_path, &runtime_dir)?;
        let mut prepared = Self::prepare_with_spawner_inner(
            config_path.clone(),
            runtime_dir.clone(),
            TEST_DAEMON_READY_TIMEOUT,
            never_spawn,
        )?;
        // After the items are moved, as when the GUI starts it.
        if !voxid::player::service::is_running(&runtime_dir) {
            daemon.player = Some(TestPlayer::start(&config_path, &runtime_dir)?);
        }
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
            config: BridgeConfig::whole(config),
            player: None,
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
            background_commit: None,
            loading_over: None,
            background_reasons: deck_commit::BackgroundReasons::default(),
            unsettled: None,
            set_aside: None,
            stops_ended: Vec::new(),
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
            last_catalog: info.catalog,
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
        match info.status {
            Some(status) => {
                bridge.observe_recording_status(&status);
                bridge.remember_status(status);
            }
            // The first answer of the periodic question brings the state in.
            None => bridge.poll.reattach_needed = true,
        }
        bridge.apply_io_diagnostics(
            info.io_diagnostics
                .map(IpcResponse::IoDiagnostics)
                .ok_or(EngineError::NotRunning),
        );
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
            config: BridgeConfig::whole(config),
            #[cfg(not(target_family = "wasm"))]
            player: None,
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
            background_commit: None,
            #[cfg(not(target_family = "wasm"))]
            loading_over: None,
            #[cfg(not(target_family = "wasm"))]
            background_reasons: deck_commit::BackgroundReasons::default(),
            #[cfg(not(target_family = "wasm"))]
            unsettled: None,
            #[cfg(not(target_family = "wasm"))]
            set_aside: None,
            #[cfg(not(target_family = "wasm"))]
            stops_ended: Vec::new(),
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Runtime directory under `parent` whose `engine.sock` adds `len` bytes to `parent`.
    fn runtime_dir(parent: &Path, len: usize) -> PathBuf {
        parent.join("a".repeat(len - "/engine.sock".len()))
    }

    fn accepts(runtime_dir: &Path, temp_dir: &Path) -> bool {
        std::panic::catch_unwind(|| assert_socket_path_fits(runtime_dir, temp_dir)).is_ok()
    }

    #[test]
    fn adr0258_i5_socket_path_limit() {
        // The temporary directory counts as 49 bytes, however long it is and whether or not it
        // ends with a slash.
        for temp_dir in [
            "/tmp",
            "/tmp/",
            "/tmp/a-directory-that-is-much-longer-than-49-bytes-on-its-own",
        ] {
            let temp_dir = Path::new(temp_dir);
            assert!(accepts(&runtime_dir(temp_dir, 103 - 49), temp_dir));
            assert!(!accepts(&runtime_dir(temp_dir, 104 - 49), temp_dir));
        }
        // Another directory counts as it is.
        let (home, temp_dir) = (Path::new("/home/me"), Path::new("/tmp"));
        assert!(accepts(&runtime_dir(home, 103 - 9), temp_dir));
        assert!(!accepts(&runtime_dir(home, 104 - 9), temp_dir));

        let too_long = runtime_dir(&std::env::temp_dir(), 104 - 49);
        let start = std::panic::catch_unwind(|| {
            TestDaemon::start(&too_long.join("config.toml"), &too_long).map(drop)
        });
        assert!(start.is_err(), "TestDaemon::start must check the path");
        assert!(!too_long.exists());
    }
}
