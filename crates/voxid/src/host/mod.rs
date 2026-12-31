//! Engine host: the resident daemon body that owns the audio engine runtime,
//! the platform I/O driver, `engine.lock`, the engine IPC endpoint
//! (`engine.sock` on Unix, a named pipe on Windows), the local HTTP/WebSocket
//! bridge, the OBS WebSocket client, telemetry SHM, and `config.toml` hot
//! reload (docs/adr/0005-audio-engine-runtime-and-control-plane.md,
//! docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md,
//! root ADR 0226 section 6).
//!
//! Front ends start the host through [`run_headless_daemon`] or
//! [`run_headless_daemon_with`] and inject only what the core crate cannot
//! own: the process signal handler and, on Linux, the PipeWire virtual backend
//! (the `voxid-pipewire` crate depends on this crate). Service registration
//! files (launchd plist, systemd unit) stay in [`crate::daemon`].

mod config_watch;
mod device_watch;
mod dispatch;
mod io_health;
mod io_resync;
mod logger;
mod preview;
mod stop_items;
mod virtual_slots;
mod waiting;

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use crate::clip_lock::ClipLocks;
use crate::clip_lock::{ClipLockReport, ClipUnlockedReason};
use crate::config::VoxidConfig;
use crate::config_merge::MergeOutcome;
use crate::engine::{
    AudioEngineRuntime, EngineStateFile, RuntimeLock, RuntimeMode, default_runtime_dir,
};
use crate::file_source::SymphoniaAudioDecoder;
use crate::io::{AudioIoDriver, PlatformAudioIoDriver};

use config_watch::{
    ConfigWatch, FileStamps, UnsavedEdits, log_dropped_edits, observe_config_files,
};
use dispatch::{DaemonTelemetryContext, handle_daemon_obs_event, handle_ipc_request};
use io_health::{
    DeviceRecovery, IoRestartOutcome, drain_io_driver_warnings, finish_io_restart, is_recovering,
    prepare_daemon_io_driver, should_clear_recent_io_warnings, spawn_io_restart,
};
use io_resync::{ResyncPart, resync_driver};
pub use logger::DaemonLogger;
use preview::PreviewHost;
use virtual_slots::{VirtualSlots, sync_virtual_toggles};
use waiting::{Host, Waiting};

/// Result type of the engine host entry points.
pub type HostResult<T> = Result<T, Box<dyn std::error::Error>>;

/// Virtual audio backend opened by the front end on Linux, where the
/// PipeWire implementation lives in a crate that depends on this one.
#[cfg(target_os = "linux")]
pub struct LinuxVirtualBackend {
    pub backend: Box<dyn crate::backend::AudioBackend>,
    pub ring_arena: Arc<crate::backend::VirtualRingArena>,
    pub warning: Option<String>,
}

/// Front-end supplied hooks for [`run_headless_daemon`].
pub struct HeadlessDaemonHooks {
    /// Installs the process stop handler (for example Ctrl-C) that sets the
    /// given flag. Called after the I/O driver starts, before the main loop, or
    /// before the wait of [`DaemonRunOptions::wait_for_lock`].
    pub install_stop_handler: Box<dyn FnOnce(Arc<AtomicBool>) -> HostResult<()>>,
    /// Opens the platform virtual backend after the runtime is created.
    #[cfg(target_os = "linux")]
    pub open_virtual_backend: Box<dyn FnOnce() -> LinuxVirtualBackend>,
}

/// Inputs of [`run_headless_daemon_with`] that the process environment
/// supplies for the default entry point (root ADR 0226 sections 2 and 11).
pub struct DaemonRunOptions {
    /// Directory holding `engine.lock` and naming the engine endpoint.
    pub runtime_dir: PathBuf,
    /// Starts with `VoxidConfig::default()` in memory when `config.toml` is
    /// missing instead of failing; the file is never created.
    pub allow_missing_config: bool,
    /// Waits for a running engine to exit instead of failing. The OS service sets it
    /// (root ADR 0242).
    pub wait_for_lock: bool,
    /// Flag that stops the main loop; the stop handler hook receives it too.
    pub stop_flag: Arc<AtomicBool>,
    /// Telemetry SHM spec (`file:<path>` or a mapping name); `None` uses
    /// `VOXID_TELEMETRY_SHM_NAME` or the per-user default.
    pub telemetry_shm_spec: Option<String>,
    /// macOS only: file backing the virtual-device SHM arena instead of the
    /// shared `/voxid-shm-v1` segment (isolated tests).
    pub virtual_shm_file: Option<PathBuf>,
    /// macOS only: whether system audio and application inputs open process taps. Tests turn it
    /// off, because opening one blocks for minutes on the macOS runners of GitHub, where nobody can
    /// answer for a permission (root ADR 0258). Without it, those inputs stay silent.
    pub process_taps: bool,
    /// Directory of `daemon.log` instead of the default one. When set, the
    /// daemon runs inside another process (tests), so it leaves the
    /// service manager's `daemon-bootstrap.log` and the process stdio alone.
    pub log_dir: Option<PathBuf>,
}

impl DaemonRunOptions {
    /// Options of `voxid run`: `VOXID_RUNTIME_DIR` / the default runtime
    /// directory, a fresh stop flag, and `VOXID_TEST_SHM_FILE` as the isolated
    /// virtual-device SHM file when set.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            runtime_dir: default_runtime_dir(),
            allow_missing_config: false,
            wait_for_lock: false,
            stop_flag: Arc::new(AtomicBool::new(false)),
            telemetry_shm_spec: None,
            virtual_shm_file: std::env::var_os("VOXID_TEST_SHM_FILE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            process_taps: true,
            log_dir: None,
        }
    }
}

/// Reloads of a file that changes again during each, before the daemon counts as ready anyway.
const MAX_RELOADS_BEFORE_READY: usize = 5;

/// Runs the headless audio engine daemon with [`DaemonRunOptions::from_env`].
pub fn run_headless_daemon(path: &Path, hooks: HeadlessDaemonHooks) -> HostResult<()> {
    run_headless_daemon_with(path, DaemonRunOptions::from_env(), hooks)
}

/// Loads `config.toml`, or the in-memory default when it is missing and
/// `allow_missing_config` is set (root ADR 0226 section 2).
fn load_daemon_config(path: &Path, allow_missing_config: bool) -> HostResult<VoxidConfig> {
    match crate::fs::load_config(path)? {
        Some(config) => Ok(config),
        None if allow_missing_config => Ok(VoxidConfig::for_first_run().normalized()),
        None => Err(format!("config file {} does not exist", path.display()).into()),
    }
}

#[cfg(not(target_os = "windows"))]
fn collect_preflight_status() -> crate::driver::DriverStatus {
    let hal_dir = std::env::var_os("VOXID_HAL_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(crate::driver::HAL_PLUGIN_DIR));
    crate::driver::inspect::collect_status(
        crate::driver::Platform::current(),
        &hal_dir,
        &crate::driver::inspect::SystemMicrophonePermissionProvider,
        &crate::driver::inspect::SystemAudioPermissionDetector,
        crate::driver::inspect::inspect_pipewire_status(),
    )
}

#[cfg(target_os = "windows")]
fn collect_preflight_status() -> crate::driver::DriverStatus {
    crate::driver::inspect::collect_status_with_windows_bridge(
        crate::driver::Platform::current(),
        Path::new(""),
        &crate::driver::inspect::SystemMicrophonePermissionProvider,
        &crate::driver::inspect::SystemAudioPermissionDetector,
        None,
        Some(&crate::driver::Win32WindowsDriverProbe),
    )
}

/// Runs the headless audio engine daemon until `options.stop_flag` is set,
/// holding `engine.lock`, serving the engine endpoint, and hot-reloading
/// `config.toml`. One body serves every OS (root ADR 0226 section 6).
pub fn run_headless_daemon_with(
    path: &Path,
    options: DaemonRunOptions,
    hooks: HeadlessDaemonHooks,
) -> HostResult<()> {
    let DaemonRunOptions {
        runtime_dir,
        allow_missing_config,
        wait_for_lock,
        stop_flag,
        telemetry_shm_spec,
        virtual_shm_file,
        process_taps,
        log_dir,
    } = options;
    let mut install_stop_handler = Some(hooks.install_stop_handler);
    // Until the lock is held, the config may still change and the log belongs to the running
    // engine, so neither is opened before the wait ends (root ADR 0242).
    let waited_lock = if wait_for_lock {
        if let Some(install) = install_stop_handler.take() {
            install(Arc::clone(&stop_flag))?;
        }
        let notify = || {
            eprintln!(
                "voxid: {}; waiting for it to exit",
                crate::engine::EngineError::AlreadyRunning
            );
        };
        match RuntimeLock::acquire_or_wait(&runtime_dir, &stop_flag, notify)? {
            Some(lock) => Some(lock),
            None => return Ok(()),
        }
    } else {
        None
    };
    // Written as soon as the lock is held, and deleted before it is released (root ADR 0260).
    let waited_state = waited_lock
        .as_ref()
        .map(|_| EngineStateFile::starting(&runtime_dir));
    let (start_stamps, config) =
        FileStamps::around_load(path, || load_daemon_config(path, allow_missing_config))?;

    let mut logger = DaemonLogger::open(&config, log_dir.as_deref());
    #[cfg(unix)]
    if log_dir.is_none() {
        logger.rotate_bootstrap_if_needed();
    }

    let driver_status = collect_preflight_status();
    let preflight = crate::driver::evaluate_preflight(&driver_status, &config);
    for warning in &preflight.warnings {
        logger.warn(
            "preflight",
            &crate::driver::format_preflight_warning(warning),
        );
    }

    let _lock = match waited_lock {
        Some(lock) => lock,
        None => RuntimeLock::acquire(&runtime_dir)?,
    };
    let state_file = waited_state.unwrap_or_else(|| EngineStateFile::starting(&runtime_dir));
    let server = crate::engine::IpcServer::bind(crate::engine::engine_endpoint(&runtime_dir))?;

    let telemetry_spec = telemetry_shm_spec
        .or_else(|| {
            std::env::var("VOXID_TELEMETRY_SHM_NAME")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(crate::engine::current_user_telemetry_shm_name);
    let mut telemetry_writer = match crate::engine::TelemetryShmWriter::create_from_spec(
        &telemetry_spec,
    ) {
        Ok(writer) => Some(writer),
        Err(err) => {
            logger.warn(
                "telemetry",
                &format!(
                    "failed to initialize telemetry SHM ({telemetry_spec}): {err}; falling back to IPC PollTelemetry"
                ),
            );
            None
        }
    };
    let mut stream_region = None;
    let initial_epoch = telemetry_writer.as_ref().map_or(1, |w| w.epoch());
    let telemetry_shm_name = telemetry_writer.as_ref().map(|w| w.shm_name());
    let mut telemetry_history = crate::engine::TelemetryHistoryBuffer::new(
        initial_epoch,
        crate::engine::TELEMETRY_SHM_CAPACITY,
    );

    let local_bridge = if config.local_bridge.enabled {
        let bridge = crate::engine::LocalBridgeServer::start_with_token(
            config.local_bridge.port,
            config.local_bridge.auth_token.as_deref(),
        )?;
        logger.set_generated_bridge_token(bridge.auth_token().to_string(), &config);
        logger.info(
            "local_bridge",
            &format!(
                "local HTTP/WebSocket bridge listening on http://{}",
                bridge.local_addr()
            ),
        );
        Some(bridge)
    } else {
        None
    };

    let mut obs_client = match crate::engine::ObsWebSocketClient::start(&config.obs_websocket) {
        Ok(client) => client,
        Err(err) => {
            logger.warn("obs_ws", &format!("OBS WebSocket client disabled: {err}"));
            None
        }
    };
    let mut last_obs_config = config.obs_websocket.clone();

    let mut runtime = AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon)?;
    #[cfg(not(target_os = "macos"))]
    let _ = virtual_shm_file;
    #[cfg(not(target_os = "windows"))]
    let mut virtual_slots = VirtualSlots::default();
    #[cfg(target_os = "windows")]
    let mut virtual_slots;
    #[cfg(target_os = "macos")]
    let virtual_shm_arena: Option<crate::backend::SharedShmArena> = {
        let opened = match virtual_shm_file {
            Some(file) => crate::backend::MacOsShmAudioBackend::open_file(file),
            None => crate::backend::MacOsShmAudioBackend::open_default(),
        };
        match opened {
            Ok(backend) => {
                let arena = crate::backend::SharedShmArena::Unix(backend.shared_arena());
                let backend = Box::new(backend.with_slots_from_device_ids());
                virtual_slots = VirtualSlots::attach(path, &mut runtime, backend, &mut logger);
                for warning in runtime.take_backend_warnings() {
                    logger.warn("backend", &warning);
                }
                Some(arena)
            }
            Err(err) => {
                logger.warn(
                    "backend",
                    &format!("failed to attach macOS SHM virtual backend: {err}"),
                );
                None
            }
        }
    };
    #[cfg(target_os = "linux")]
    let (virtual_ring_arena, virtual_device_ids) = {
        let LinuxVirtualBackend {
            backend,
            ring_arena: arena,
            warning,
        } = (hooks.open_virtual_backend)();
        if let Some(w) = warning {
            logger.warn("backend", &w);
            runtime.push_backend_warning(w);
        }
        runtime.attach_virtual_backend(backend);
        for w in runtime.take_backend_warnings() {
            logger.warn("backend", &w);
        }
        (Some(arena), runtime.virtual_backend_device_ids().clone())
    };
    #[cfg(target_os = "windows")]
    let virtual_shm_arena: Option<crate::backend::SharedShmArena> = {
        let (backend, warning) = crate::backend::WindowsVirtualAudioBackend::open_default();
        if let Some(w) = warning {
            logger.warn("backend", &w);
            runtime.push_backend_warning(w);
        }
        let arena = backend
            .shared_arena()
            .map(crate::backend::SharedShmArena::Windows);
        let backend = Box::new(backend.with_slots_from_device_ids());
        virtual_slots = VirtualSlots::attach(path, &mut runtime, backend, &mut logger);
        for w in runtime.take_backend_warnings() {
            logger.warn("backend", &w);
        }
        arena
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let virtual_shm_arena: Option<crate::backend::SharedShmArena> = None;
    #[cfg(target_os = "macos")]
    runtime.enable_clip_locks(ClipLocks::new(
        Box::new(crate::clip_lock::MacOsPageLocker),
        crate::clip_lock::CLIP_LOCK_BUDGET_BYTES,
    ));
    let mut startup_warnings = Vec::new();
    for (id, err) in runtime.load_file_sources(&SymphoniaAudioDecoder) {
        let msg = format!(
            "{}`{id}`: {err}",
            crate::diagnostics::FILE_SOURCE_WARNING_PREFIX
        );
        logger.warn("file_source", &msg);
        startup_warnings.push(msg);
    }
    let block_frames = runtime.config().audio.buffer_frames.max(64) as usize;
    let mut io_driver = prepare_daemon_io_driver(
        block_frames,
        virtual_shm_arena.as_ref(),
        #[cfg(target_os = "linux")]
        virtual_ring_arena.as_ref(),
        #[cfg(target_os = "linux")]
        &virtual_device_ids,
    );
    #[cfg(target_os = "macos")]
    io_driver.set_process_taps_enabled(process_taps);
    #[cfg(not(target_os = "macos"))]
    let _ = process_taps;
    #[cfg(any(unix, target_os = "windows"))]
    io_driver.set_virtual_slots(runtime.virtual_slot_map());
    if let Some(graph) = runtime.take_graph() {
        let outcome = io_driver.start_with_config_and_fallback(
            graph,
            runtime.config(),
            "audio driver startup",
        );
        // Driver start fallbacks also go to `IoDiagnostics.recent_warnings`, which the GUI
        // shows (ADR 0111, root ADR 0226).
        for warning in outcome.warnings {
            logger.warn("io", &warning);
            startup_warnings.push(warning);
        }
        if let Some(unrecovered) = outcome.unrecovered_graph {
            runtime.restore_graph(unrecovered);
        }
    }
    #[cfg(target_os = "macos")]
    crate::io_macos::ensure_service_restarted_listener_registered();
    let initial_stats = io_driver.stats();
    let mut io_driver_opt = Some(io_driver);
    let mut io_restart_rx: Option<std::sync::mpsc::Receiver<IoRestartOutcome>> = None;
    let mut pending_recovery: Option<(crate::diagnostics::IoRecoveryTrigger, Instant)> = None;
    let mut device_recovery = DeviceRecovery::default();
    let mut faults_before_restart = Vec::new();
    let mut io_stall_monitor = crate::io::IoStallMonitor::new(
        crate::io::coreaudio_restart_generation(),
        initial_stats.callbacks_processed,
        Instant::now(),
    );
    let mut metrics_tracker = crate::diagnostics::DiagnosticMetricsTracker::new(
        crate::diagnostics::IoDiagnosticSnapshot::from_driver_stats(initial_stats),
    );
    let mut last_metrics_eval_at = Instant::now();
    let mut recent_io_warnings: VecDeque<String> = VecDeque::new();
    for warning in startup_warnings {
        crate::diagnostics::push_recent_io_warning(&mut recent_io_warnings, warning);
    }

    if let Some(install) = install_stop_handler {
        install(Arc::clone(&stop_flag))?;
    }

    {
        let log_path = logger.log_path_display();
        logger.info(
            "daemon",
            &format!(
                "running headless pid={} inputs={} outputs={} sample_rate={} buffer_frames={} clock_mode={:?} log_path={}",
                std::process::id(),
                runtime.config().inputs.len(),
                runtime.config().outputs.len(),
                runtime.config().audio.sample_rate,
                block_frames,
                initial_stats.clock_mode,
                log_path,
            ),
        );
        let mut out = std::io::stdout().lock();
        let _ = writeln!(
            out,
            "voxid: running headless with {} inputs and {} outputs at {} Hz (press Ctrl-C to stop)",
            runtime.config().inputs.len(),
            runtime.config().outputs.len(),
            runtime.config().audio.sample_rate
        );
        let _ = out.flush();
    }

    let mut config_watch = ConfigWatch::new(start_stamps);
    let mut unsaved_edits = UnsavedEdits::new(runtime.config().clone());
    let mut waiting = Waiting::default();
    let mut preview = PreviewHost::new();
    let mut logged_clip_locks = ClipLockReport::default();
    let mut logged_stream_error = None;

    // A front end takes over what the first `GetConfig` returns, so a save during the start must be
    // in there (root ADR 0260 I5).
    let mut adopted_before_requests = false;
    for _ in 0..MAX_RELOADS_BEFORE_READY {
        adopted_before_requests |= observe_config_files(
            path,
            &mut config_watch,
            &mut runtime,
            &mut unsaved_edits,
            &mut logger,
            Instant::now(),
        );
        if !reload_changed_file(
            path,
            &mut config_watch,
            &mut runtime,
            io_driver_opt.as_mut(),
            &mut unsaved_edits,
            &mut recent_io_warnings,
            &mut logger,
        ) {
            break;
        }
        adopted_before_requests = true;
    }

    state_file.mark_ready();
    while !stop_flag.load(Ordering::SeqCst) {
        if let Some(rx) = &io_restart_rx {
            match rx.try_recv() {
                Ok(outcome) => {
                    io_restart_rx = None;
                    let recovery_info = pending_recovery.take();
                    io_driver_opt = Some(finish_io_restart(
                        outcome,
                        recovery_info,
                        &mut runtime,
                        &mut io_stall_monitor,
                        &mut recent_io_warnings,
                        &mut logger,
                        |driver, runtime, recent_io_warnings, logger| {
                            waiting.end_recovery(
                                driver,
                                &mut Host {
                                    path,
                                    runtime,
                                    watch: &mut config_watch,
                                    edits: &mut unsaved_edits,
                                    recent_io_warnings,
                                    logger,
                                },
                            );
                        },
                    ));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    io_restart_rx = None;
                    pending_recovery = None;
                    logger.warn(
                        "io_recovery",
                        "I/O recovery worker disconnected unexpectedly",
                    );
                }
            }
        }

        if io_restart_rx.is_none()
            && let Some(driver) = io_driver_opt.as_mut()
        {
            let now = Instant::now();
            let restart_generation = crate::io::coreaudio_restart_generation();
            let turn = device_recovery.turn(driver, now, &mut logger);
            let stats = driver.stats();
            if turn.reopened
                && should_clear_recent_io_warnings(
                    !runtime.file_source_faults().is_empty(),
                    Some(stats),
                    runtime.config(),
                )
            {
                recent_io_warnings.clear();
            }
            // The callbacks pause while AUHAL leaves a lost device. In timer mode the monitor
            // looks only for a coreaudiod restart, which must not wait (root ADR 0259).
            let monitored_mode = if device_recovery.waits_to_close() {
                crate::telemetry::IoClockMode::TimerFallback
            } else {
                stats.clock_mode
            };
            let trigger = io_stall_monitor
                .evaluate_with_reason(
                    monitored_mode,
                    stats.callbacks_processed,
                    restart_generation,
                    now,
                    false,
                )
                .or(turn.restart)
                .or_else(|| device_recovery.timing_restart(|| driver.output_timing_changed(now)));
            // A restart opens the devices as configured now. Otherwise the changes that waited for
            // the lost streams reach the devices here (root ADR 0287).
            if trigger.is_none()
                && turn.closed_lost_streams
                && waiting.end_recovery(
                    driver,
                    &mut Host {
                        path,
                        runtime: &mut runtime,
                        watch: &mut config_watch,
                        edits: &mut unsaved_edits,
                        recent_io_warnings: &mut recent_io_warnings,
                        logger: &mut logger,
                    },
                )
            {
                io_stall_monitor.reset(
                    restart_generation,
                    driver.stats().callbacks_processed,
                    Instant::now(),
                );
            }
            if let Some(trigger) = trigger
                && let Some(mut driver) = io_driver_opt.take()
            {
                #[cfg(any(unix, target_os = "windows"))]
                driver.set_virtual_slots(runtime.virtual_slot_map());
                faults_before_restart = driver.faulted_devices().to_vec();
                pending_recovery = Some((trigger, Instant::now()));
                io_restart_rx = Some(spawn_io_restart(driver, runtime.config().clone()));
            }
        }

        // What waited goes before the requests (root ADR 0287).
        if waiting.is_any() || config_watch.reload_at().is_some() {
            let revision = runtime.config_revision();
            let is_away = is_recovering(io_driver_opt.as_ref());
            adopted_before_requests |= waiting.run(
                &mut Host {
                    path,
                    runtime: &mut runtime,
                    watch: &mut config_watch,
                    edits: &mut unsaved_edits,
                    recent_io_warnings: &mut recent_io_warnings,
                    logger: &mut logger,
                },
                io_driver_opt.as_mut(),
                is_away,
                Instant::now(),
            );
            // What did not switch at the end of the recovery may do so after another change.
            if runtime.config_revision() != revision
                && let Some(driver) = io_driver_opt.as_mut()
                && resync_driver(driver, &mut runtime, &mut logger, ResyncPart::All)
            {
                io_stall_monitor.reset(
                    crate::io::coreaudio_restart_generation(),
                    driver.stats().callbacks_processed,
                    Instant::now(),
                );
            }
        }

        drain_io_driver_warnings(io_driver_opt.as_mut(), &mut recent_io_warnings, &mut logger);

        let metrics_interval = Duration::from_millis(runtime.config().logging.metrics_interval_ms);
        if last_metrics_eval_at.elapsed() >= metrics_interval {
            last_metrics_eval_at = Instant::now();
            if let Some(driver) = io_driver_opt.as_mut() {
                drain_io_driver_warnings(Some(driver), &mut recent_io_warnings, &mut logger);
                let snap =
                    crate::diagnostics::IoDiagnosticSnapshot::from_driver_stats(driver.stats());
                if let Some((level, msg)) = metrics_tracker.evaluate(snap) {
                    logger.log(level, "metrics", &msg);
                }
            }
        }

        runtime.drain_waveform_buckets(|bucket| {
            let mut b = bucket;
            if let Some(writer) = telemetry_writer.as_mut() {
                b.seq = writer.push(b);
            }
            let _ = telemetry_history.push(b);
        });

        let telemetry_ctx = DaemonTelemetryContext {
            shm_name: telemetry_shm_name.as_deref(),
            stream_shm: None,
            history: &telemetry_history,
        };
        // The front end saves an edit before it sends the next one, so looking at the files
        // before each request keeps that save from undoing the next edit later.
        let mut config_adopted = std::mem::take(&mut adopted_before_requests);
        let _ = server.poll(|req| {
            let stream_shm = if matches!(
                req,
                crate::engine::IpcRequest::Hello {
                    protocol_version: crate::engine::STREAM_HELLO_PROTOCOL_VERSION,
                }
            ) {
                if stream_region.is_none() {
                    stream_region = open_stream_region(&runtime_dir, &mut logger).map(Arc::new);
                    if let Some(region) = &stream_region {
                        runtime.attach_stream_region(Arc::clone(region));
                        // The peer finds the inputs in the table when it opens the region.
                        sync_stream_inputs(&mut runtime, &mut logged_stream_error, &mut logger);
                    }
                }
                stream_region
                    .as_ref()
                    .map(|region| (region.name(), region.epoch()))
            } else {
                None
            };
            let ipc_context = DaemonTelemetryContext {
                stream_shm,
                ..telemetry_ctx
            };
            config_adopted |= observe_config_files(
                path,
                &mut config_watch,
                &mut runtime,
                &mut unsaved_edits,
                &mut logger,
                Instant::now(),
            );
            if matches!(req, crate::engine::IpcRequest::GetConfig)
                && waiting.lets_file_in(is_recovering(io_driver_opt.as_ref()))
            {
                config_adopted |= reload_changed_file(
                    path,
                    &mut config_watch,
                    &mut runtime,
                    io_driver_opt.as_mut(),
                    &mut unsaved_edits,
                    &mut recent_io_warnings,
                    &mut logger,
                );
            }
            let mut host = Host {
                path,
                runtime: &mut runtime,
                watch: &mut config_watch,
                edits: &mut unsaved_edits,
                recent_io_warnings: &mut recent_io_warnings,
                logger: &mut logger,
            };
            let note = waiting.before_request(&req, &mut host);
            let answer = handle_ipc_request(
                path,
                &mut runtime,
                io_driver_opt.as_mut(),
                req,
                &stop_flag,
                &ipc_context,
                &mut unsaved_edits,
                Instant::now(),
                &mut logger,
                &mut recent_io_warnings,
                &faults_before_restart,
                &mut preview,
            );
            let mut host = Host {
                path,
                runtime: &mut runtime,
                watch: &mut config_watch,
                edits: &mut unsaved_edits,
                recent_io_warnings: &mut recent_io_warnings,
                logger: &mut logger,
            };
            waiting.after_request(note, &answer, &mut host);
            answer
        });
        if let Some(ref bridge) = local_bridge {
            let _ = bridge.poll(|req| {
                config_adopted |= observe_config_files(
                    path,
                    &mut config_watch,
                    &mut runtime,
                    &mut unsaved_edits,
                    &mut logger,
                    Instant::now(),
                );
                if matches!(req, crate::engine::IpcRequest::GetConfig)
                    && waiting.lets_file_in(is_recovering(io_driver_opt.as_ref()))
                {
                    config_adopted |= reload_changed_file(
                        path,
                        &mut config_watch,
                        &mut runtime,
                        io_driver_opt.as_mut(),
                        &mut unsaved_edits,
                        &mut recent_io_warnings,
                        &mut logger,
                    );
                }
                let mut host = Host {
                    path,
                    runtime: &mut runtime,
                    watch: &mut config_watch,
                    edits: &mut unsaved_edits,
                    recent_io_warnings: &mut recent_io_warnings,
                    logger: &mut logger,
                };
                let note = waiting.before_request(&req, &mut host);
                let answer = handle_ipc_request(
                    path,
                    &mut runtime,
                    io_driver_opt.as_mut(),
                    req,
                    &stop_flag,
                    &telemetry_ctx,
                    &mut unsaved_edits,
                    Instant::now(),
                    &mut logger,
                    &mut recent_io_warnings,
                    &faults_before_restart,
                    &mut preview,
                );
                let mut host = Host {
                    path,
                    runtime: &mut runtime,
                    watch: &mut config_watch,
                    edits: &mut unsaved_edits,
                    recent_io_warnings: &mut recent_io_warnings,
                    logger: &mut logger,
                };
                waiting.after_request(note, &answer, &mut host);
                answer
            });
        }
        // After both request sources, so a `PreviewStatus` that waited behind a long pause of
        // this loop renews the lease before it is checked (root ADR 0230).
        preview.tick(&mut runtime, Instant::now());
        if let Some(err) = runtime.poll_recording_failure() {
            logger.warn("recording", &err.to_string());
        }
        if let Some(ref client) = obs_client {
            let mut events = Vec::new();
            client.poll(|ev| events.push(ev));
            for ev in events {
                handle_daemon_obs_event(
                    path,
                    &mut runtime,
                    io_driver_opt.as_mut(),
                    ev,
                    &mut unsaved_edits,
                    &mut waiting,
                    config_watch.reload_at().is_some(),
                    &mut logger,
                );
            }
        }

        let now = Instant::now();
        config_adopted |= observe_config_files(
            path,
            &mut config_watch,
            &mut runtime,
            &mut unsaved_edits,
            &mut logger,
            now,
        );
        let is_away = is_recovering(io_driver_opt.as_ref());
        let config_reloaded = waiting.run(
            &mut Host {
                path,
                runtime: &mut runtime,
                watch: &mut config_watch,
                edits: &mut unsaved_edits,
                recent_io_warnings: &mut recent_io_warnings,
                logger: &mut logger,
            },
            io_driver_opt.as_mut(),
            is_away,
            now,
        );
        if (config_adopted || config_reloaded) && runtime.config().obs_websocket != last_obs_config
        {
            last_obs_config = runtime.config().obs_websocket.clone();
            obs_client = match crate::engine::ObsWebSocketClient::start(&last_obs_config) {
                Ok(client) => client,
                Err(err) => {
                    logger.warn(
                        "obs_ws",
                        &format!("OBS WebSocket client reload failed: {err}"),
                    );
                    None
                }
            };
        }

        // Every way to change the configuration in this loop has run by now.
        sync_stream_inputs(&mut runtime, &mut logged_stream_error, &mut logger);
        sync_virtual_toggles(
            &mut runtime,
            Instant::now(),
            &mut recent_io_warnings,
            &mut logger,
        );
        virtual_slots.save(&runtime, &mut logger);
        // And every way to load files.
        if let Some(report) = runtime.clip_lock_report() {
            log_clip_locks(report, &mut logged_clip_locks, &mut logger);
        }

        let wait_timeout = compute_daemon_wait_timeout(
            config_watch
                .wakes_at()
                .filter(|_| waiting.lets_file_in(is_away)),
            Instant::now(),
        );
        if let Err(err) = server.wait_for_readiness(wait_timeout, None) {
            logger.warn("ipc", &format!("wait failed: {err}"));
            std::thread::sleep(wait_timeout);
        }
    }

    if let Some(rx) = io_restart_rx.take()
        && let Ok(outcome) = rx.recv()
    {
        if let Some(graph) = outcome.restored_graph {
            runtime.restore_graph(graph);
        }
        io_driver_opt = Some(outcome.driver);
    }
    let final_stats = io_driver_opt.as_ref().map(|d| d.stats());
    if let Some(mut io_driver) = io_driver_opt.take() {
        drain_io_driver_warnings(Some(&mut io_driver), &mut recent_io_warnings, &mut logger);
        if let Ok(Some(graph)) = io_driver.stop() {
            runtime.restore_graph(graph);
        }
        drain_io_driver_warnings(Some(&mut io_driver), &mut recent_io_warnings, &mut logger);
    }
    let _ = runtime.drain_returned_clips();
    runtime.stop();
    drop(server);
    if let Some(stats) = final_stats {
        logger.info(
            "daemon",
            &format!(
                "stopped reason=shutdown callbacks={} input_xruns={} output_xruns={} capture_xruns={} capture_discard_events={} capture_discard_frames={} faulted_slots={} last_render_status={}",
                stats.callbacks_processed,
                stats.input_xruns,
                stats.output_xruns,
                stats.capture_xruns,
                stats.capture_discard_events,
                stats.capture_discard_frames,
                stats.faulted_slots,
                stats.last_render_status,
            ),
        );
    } else {
        logger.info("daemon", "stopped reason=shutdown");
    }
    Ok(())
}

fn compute_daemon_wait_timeout(pending_reload_at: Option<Instant>, now: Instant) -> Duration {
    match pending_reload_at {
        Some(deadline) => deadline
            .saturating_duration_since(now)
            .min(crate::engine::DEFAULT_DAEMON_WAIT_TIMEOUT),
        None => crate::engine::DEFAULT_DAEMON_WAIT_TIMEOUT,
    }
}

/// Reloads a changed `config.toml` at once instead of after the debounce, and returns whether it
/// did. A file that is invalid, because it may still be written, waits for the debounce.
fn reload_changed_file(
    path: &Path,
    watch: &mut ConfigWatch,
    runtime: &mut AudioEngineRuntime,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    edits: &mut UnsavedEdits,
    recent_io_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) -> bool {
    let now = Instant::now();
    let reloaded = watch.reload_at().is_some()
        && reload_from_disk(
            path,
            runtime,
            io_driver,
            edits,
            now,
            recent_io_warnings,
            logger,
        )
        .is_ok();
    if reloaded {
        watch.cancel_reload();
    }
    reloaded
}

/// Reads `config.toml`, and lays the edits that it does not have yet over it.
fn read_merged_file(
    path: &Path,
    running: &VoxidConfig,
    edits: &UnsavedEdits,
    now: Instant,
) -> HostResult<(VoxidConfig, MergeOutcome)> {
    let text = fs::read_to_string(path)?;
    let file = VoxidConfig::from_toml_str(&text)
        .map_err(|e| crate::engine::EngineError::InvalidConfig(e.to_string()))?;
    let merged = edits.merge_into(&file, running, now)?;
    Ok((file, merged))
}

/// Takes in `config.toml` and keeps the edits that it does not have yet (root ADR 0241). Changes
/// nothing when the command queue has no room for the whole file (root ADR 0287).
fn reload_from_disk(
    path: &Path,
    runtime: &mut AudioEngineRuntime,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    edits: &mut UnsavedEdits,
    now: Instant,
    recent_io_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) -> HostResult<()> {
    let (file, merged) = read_merged_file(path, runtime.config(), edits, now)?;
    crate::engine::commit_whole_config_on_runtime(runtime, &merged.config, io_driver)?;
    file_applied(
        file,
        &merged.dropped_keys,
        runtime,
        edits,
        recent_io_warnings,
        logger,
    );
    Ok(())
}

/// Records that the engine runs `file` now.
fn file_applied(
    file: VoxidConfig,
    dropped_keys: &[String],
    runtime: &mut AudioEngineRuntime,
    edits: &mut UnsavedEdits,
    recent_io_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) {
    edits.file_taken_in(file, runtime.config());
    log_dropped_edits(logger, dropped_keys);
    logger.sync_from_config(runtime.config());
    // A reload may rebuild the I/O; its driver warnings go to `IoDiagnostics` too
    // (ADR 0111, root ADR 0226).
    for warning in runtime.take_backend_warnings() {
        logger.warn("backend", &warning);
        crate::diagnostics::push_recent_io_warning(recent_io_warnings, warning);
    }
}

/// Writes one line to `daemon.log` when the locked clips changed since the last line
/// (root ADR 0250).
fn log_clip_locks(report: &ClipLockReport, logged: &mut ClipLockReport, logger: &mut DaemonLogger) {
    if report == logged {
        return;
    }
    let locked = format!("locked_bytes={}", report.locked_bytes);
    if report.unlocked.is_empty() {
        logger.info("clip_lock", &locked);
    } else {
        let unlocked: Vec<String> = report
            .unlocked
            .iter()
            .map(|clip| {
                let reason = match &clip.reason {
                    ClipUnlockedReason::OverBudget => "over budget",
                    ClipUnlockedReason::LockFailed(message) => message,
                };
                format!(
                    "{:?} `{}` bytes={} ({reason})",
                    clip.kind, clip.id, clip.bytes
                )
            })
            .collect();
        logger.warn(
            "clip_lock",
            &format!("{locked} not locked: {}", unlocked.join(", ")),
        );
    }
    *logged = report.clone();
}

/// Follows a change of the deck inputs, and logs an error that differs from the last one. A full
/// queue is no fault; the next turn tries again.
fn sync_stream_inputs(
    runtime: &mut AudioEngineRuntime,
    logged: &mut Option<String>,
    logger: &mut DaemonLogger,
) {
    let error = match runtime.sync_stream_inputs() {
        Ok(()) | Err(crate::engine::EngineError::CommandQueueFull) => None,
        Err(err) => Some(err.to_string()),
    };
    if let Some(message) = error.as_deref()
        && error != *logged
    {
        logger.warn("stream_shm", message);
    }
    *logged = error;
}

/// The legacy daemon does not create a stream mapping until a local peer asks for one.
fn open_stream_region(
    runtime_dir: &Path,
    logger: &mut DaemonLogger,
) -> Option<crate::stream_shm::StreamRegion> {
    match crate::stream_shm::StreamRegion::create_for_daemon(runtime_dir) {
        Ok(region) => {
            if region.locked_bytes() < region.byte_len() {
                logger.warn(
                    "stream_shm",
                    &format!(
                        "locked {} bytes of stream shared memory; remaining pages are unlocked",
                        region.locked_bytes(),
                    ),
                );
            }
            Some(region)
        }
        Err(error) => {
            logger.warn(
                "stream_shm",
                &format!("could not create stream shared memory: {error}"),
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0250_clip_lock_line_is_written_only_when_the_result_changes() {
        use crate::clip_lock::UnlockedClip;
        use crate::engine::FaultedSourceKind;

        let dir = std::env::temp_dir().join(format!("vx250-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut logger = DaemonLogger::open(&VoxidConfig::default(), Some(&dir));
        let mut logged = ClipLockReport::default();
        let all_locked = ClipLockReport {
            locked_bytes: 32768,
            unlocked: Vec::new(),
        };
        let unlocked = |kind, id: &str, reason| UnlockedClip {
            kind,
            id: id.to_string(),
            bytes: 16384,
            reason,
        };
        let some_unlocked = ClipLockReport {
            locked_bytes: 32768,
            unlocked: vec![
                unlocked(
                    FaultedSourceKind::SeButton,
                    "pad",
                    ClipUnlockedReason::LockFailed("no memory".to_string()),
                ),
                unlocked(
                    FaultedSourceKind::BgmTrack,
                    "long",
                    ClipUnlockedReason::OverBudget,
                ),
            ],
        };
        for report in [
            &ClipLockReport::default(),
            &all_locked,
            &all_locked,
            &some_unlocked,
            &some_unlocked,
            &all_locked,
        ] {
            log_clip_locks(report, &mut logged, &mut logger);
        }

        let text = fs::read_to_string(dir.join("daemon.log")).unwrap();
        let records: Vec<&str> = text
            .lines()
            .map(|line| line.split_once(' ').unwrap().1)
            .collect();
        assert_eq!(
            records,
            [
                "INFO clip_lock: locked_bytes=32768",
                "WARN clip_lock: locked_bytes=32768 not locked: \
                 SeButton `pad` bytes=16384 (no memory), BgmTrack `long` bytes=16384 (over budget)",
                "INFO clip_lock: locked_bytes=32768",
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0226_reload_from_disk_records_rebuild_warnings_for_io_diagnostics() {
        use crate::config::{InputDevice, OutputDevice};
        use crate::edit::TrackDeck;

        let dir = std::env::temp_dir().join(format!("vx226-reload-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        cfg.outputs.push(OutputDevice::new("out", "Out"));
        let cfg = cfg.normalized();
        let mut runtime =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
        let mut logger = DaemonLogger::open(&cfg, Some(&dir.join("logs")));

        // Adding an input rebuilds the I/O; the missing file yields a backend warning.
        let missing = dir.join("missing.wav").display().to_string();
        let next = crate::edit::add_track(&cfg, TrackDeck::Bgm, "BGM", &missing)
            .unwrap()
            .0;
        crate::fs::save_config(&path, &next).unwrap();

        let mut recent = VecDeque::new();
        let mut edits = UnsavedEdits::new(cfg);
        reload_from_disk(
            &path,
            &mut runtime,
            None,
            &mut edits,
            Instant::now(),
            &mut recent,
            &mut logger,
        )
        .unwrap();
        assert!(
            recent
                .iter()
                .any(|w| crate::diagnostics::is_file_source_warning(w)),
            "rebuild warnings must reach recent_io_warnings: {recent:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0192_file_warnings_list_each_current_failure_once() {
        use crate::config::{InputDevice, OutputDevice};
        use crate::edit::TrackDeck;
        use crate::host::io_health::build_io_diagnostics_snapshot;

        let dir = std::env::temp_dir().join(format!("vx192-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic", "Mic"));
        cfg.outputs.push(OutputDevice::new("out", "Out"));
        let mut cfg = cfg.normalized();
        for name in ["one", "two"] {
            let missing = dir.join(format!("{name}.wav")).display().to_string();
            cfg = crate::edit::add_track(&cfg, TrackDeck::Bgm, name, &missing)
                .unwrap()
                .0;
        }
        let mut runtime =
            AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
        let mut logger = DaemonLogger::open(&cfg, Some(&dir.join("logs")));
        let mut edits = UnsavedEdits::new(cfg.clone());
        let mut recent = VecDeque::from(["another warning".to_string()]);
        let mut reload = |runtime: &mut AudioEngineRuntime, n: u32| {
            // A new input rebuilds the graph, which loads the files again.
            let id = format!("mic{n}");
            cfg.inputs.push(InputDevice::new(&id, &id));
            crate::fs::save_config(&path, &cfg).unwrap();
            let now = Instant::now();
            reload_from_disk(
                &path,
                runtime,
                None,
                &mut edits,
                now,
                &mut recent,
                &mut logger,
            )
            .unwrap();
            build_io_diagnostics_snapshot(runtime, None, &[], &recent).recent_warnings
        };

        let mut warnings = Vec::new();
        for n in 1..=3 {
            warnings = reload(&mut runtime, n);
        }
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert_eq!(warnings[0], "another warning");
        assert!(warnings[1].contains("one.wav") && warnings[2].contains("two.wav"));

        let mut wav = crate::recording::write_wav_header_bytes(8 * 480).to_vec();
        wav.extend([0; 8 * 480]);
        fs::write(dir.join("one.wav"), wav).unwrap();
        let warnings = reload(&mut runtime, 4);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[1].contains("two.wav"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0176_a5_compute_daemon_wait_timeout_caps_and_shrinks_for_reload_debounce() {
        let now = Instant::now();
        assert_eq!(
            compute_daemon_wait_timeout(None, now),
            crate::engine::DEFAULT_DAEMON_WAIT_TIMEOUT
        );
        // Far-future deadline caps at DEFAULT_DAEMON_WAIT_TIMEOUT (10 ms).
        assert_eq!(
            compute_daemon_wait_timeout(Some(now + Duration::from_millis(50)), now),
            crate::engine::DEFAULT_DAEMON_WAIT_TIMEOUT
        );
        // Near-term deadline shrinks wait timeout to remaining duration.
        assert_eq!(
            compute_daemon_wait_timeout(Some(now + Duration::from_millis(3)), now),
            Duration::from_millis(3)
        );
        // Past deadline saturates to zero.
        assert_eq!(
            compute_daemon_wait_timeout(Some(now - Duration::from_millis(5)), now),
            Duration::ZERO
        );
    }
}
