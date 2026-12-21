//! Engine host: the resident daemon body that owns the audio engine runtime,
//! the platform I/O driver, `engine.lock`, the `engine.sock` IPC server, the
//! local HTTP/WebSocket bridge, the OBS WebSocket client, telemetry SHM, and
//! `config.toml` hot reload (docs/adr/0005-audio-engine-runtime-and-control-plane.md,
//! docs/adr/0162-resident-daemon-lifecycle-and-headless-persistence.md).
//!
//! Front ends start the host through [`run_headless_daemon`] and inject only
//! what the core crate cannot own: the process signal handler and, on Linux,
//! the PipeWire virtual backend (the `voxid-pipewire` crate depends on this
//! crate). Service registration files (launchd plist, systemd unit) stay in
//! [`crate::daemon`].

#[cfg(all(unix, not(target_arch = "wasm32")))]
mod dispatch;
#[cfg(all(unix, not(target_arch = "wasm32")))]
mod io_health;
mod logger;

#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::collections::VecDeque;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::fs;
use std::io::Write;
use std::path::Path;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::time::{Instant, SystemTime};

use crate::config::VoxidConfig;
use crate::engine::{AudioEngineRuntime, RuntimeMode};
#[cfg(all(unix, not(target_arch = "wasm32")))]
use crate::engine::{RuntimeLock, default_runtime_dir, socket_file_path};
use crate::file_source::SymphoniaAudioDecoder;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use crate::io::{AudioIoDriver, PlatformAudioIoDriver};

#[cfg(all(unix, not(target_arch = "wasm32")))]
use dispatch::{DaemonTelemetryContext, handle_daemon_obs_event, handle_ipc_request};
#[cfg(all(unix, not(target_arch = "wasm32")))]
use io_health::{
    IoRestartOutcome, drain_io_driver_warnings, maybe_clear_recent_io_warnings_after_restart,
    prepare_daemon_io_driver, spawn_io_restart,
};
pub use logger::DaemonLogger;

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
    /// given flag. Called after the I/O driver starts, before the main loop.
    pub install_stop_handler: Box<dyn FnOnce(Arc<AtomicBool>) -> HostResult<()>>,
    /// Opens the platform virtual backend after the runtime is created.
    #[cfg(target_os = "linux")]
    pub open_virtual_backend: Box<dyn FnOnce() -> LinuxVirtualBackend>,
}

/// Runs the headless audio engine daemon until the stop flag passed to
/// [`HeadlessDaemonHooks::install_stop_handler`] is set, holding `engine.lock`,
/// serving `engine.sock`, and hot-reloading `config.toml`.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub fn run_headless_daemon(path: &Path, hooks: HeadlessDaemonHooks) -> HostResult<()> {
    let config = crate::fs::load_config(path)?
        .ok_or_else(|| format!("config file {} does not exist", path.display()))?;

    let mut logger = DaemonLogger::open(&config);
    logger.rotate_bootstrap_if_needed();

    let hal_dir = std::env::var_os("VOXID_HAL_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(crate::driver::HAL_PLUGIN_DIR));
    let driver_status = crate::driver::inspect::collect_status(
        crate::driver::Platform::current(),
        &hal_dir,
        &crate::driver::inspect::SystemMicrophonePermissionProvider,
        &crate::driver::inspect::SystemAudioPermissionDetector,
        crate::driver::inspect::inspect_pipewire_status(),
    );
    let preflight = crate::driver::evaluate_preflight(&driver_status, &config);
    for warning in &preflight.warnings {
        logger.warn(
            "preflight",
            &crate::driver::format_preflight_warning(warning),
        );
    }

    let runtime_dir = default_runtime_dir();
    let _lock = RuntimeLock::acquire(&runtime_dir)?;
    let sock_path = socket_file_path(&runtime_dir);
    let server = crate::engine::IpcServer::bind(&sock_path)?;

    let telemetry_spec = std::env::var("VOXID_TELEMETRY_SHM_NAME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(
            || crate::engine::default_telemetry_shm_name(crate::engine::current_euid()),
        );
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
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut virtual_shm_arena: Option<Arc<crate::backend::ShmArena>> = None;
    #[cfg(target_os = "macos")]
    {
        match crate::backend::MacOsShmAudioBackend::open_default() {
            Ok(backend) => {
                virtual_shm_arena = Some(backend.shared_arena());
                runtime.attach_virtual_backend(Box::new(backend));
                for warning in runtime.take_backend_warnings() {
                    logger.warn("backend", &warning);
                }
            }
            Err(err) => {
                logger.warn(
                    "backend",
                    &format!("failed to attach macOS SHM virtual backend: {err}"),
                );
            }
        }
    }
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
    let mut startup_file_warnings = Vec::new();
    for (id, err) in runtime.load_file_sources(&SymphoniaAudioDecoder) {
        let msg = format!("failed to load audio file for `{id}`: {err}");
        logger.warn("file_source", &msg);
        startup_file_warnings.push(msg);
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
    if let Some(graph) = runtime.take_graph() {
        let outcome = io_driver.start_with_config_and_fallback(
            graph,
            runtime.config(),
            "audio driver startup",
        );
        for warning in outcome.warnings {
            logger.warn("io", &warning);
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
    for warning in startup_file_warnings {
        crate::diagnostics::push_recent_io_warning(&mut recent_io_warnings, warning);
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    (hooks.install_stop_handler)(Arc::clone(&stop_flag))?;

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

    let mut last_config_mtime = file_mtime(path);
    let mut last_snap_mtime =
        active_snapshot_path(path, runtime.config()).and_then(|p| file_mtime(&p));
    let mut pending_reload_at: Option<Instant> = None;

    while !stop_flag.load(Ordering::SeqCst) {
        if let Some(rx) = &io_restart_rx {
            match rx.try_recv() {
                Ok(outcome) => {
                    io_restart_rx = None;
                    let recovery_info = pending_recovery.take();
                    for warning in &outcome.warnings {
                        logger.warn("io_recovery", warning);
                        crate::diagnostics::push_recent_io_warning(
                            &mut recent_io_warnings,
                            warning.clone(),
                        );
                    }
                    if let Some(graph) = outcome.restored_graph {
                        runtime.restore_graph(graph);
                    }
                    let mut recovered_driver = outcome.driver;
                    let recovered_stats = recovered_driver.stats();
                    maybe_clear_recent_io_warnings_after_restart(
                        &mut recovered_driver,
                        runtime.config(),
                        &outcome.warnings,
                        &mut recent_io_warnings,
                        &mut logger,
                    );
                    let new_gen = crate::io::coreaudio_restart_generation();
                    let (trigger_desc, elapsed_ms) = match recovery_info {
                        Some((trigger, started_at)) => (
                            match trigger {
                                crate::diagnostics::IoRecoveryTrigger::CoreAudioGenerationBump {
                                    from,
                                    to,
                                } => format!(
                                    "trigger={} old_gen={from} new_gen={to}",
                                    trigger.kind_str()
                                ),
                                crate::diagnostics::IoRecoveryTrigger::CallbackStall {
                                    stalled_ms,
                                    callbacks_processed,
                                } => format!(
                                    "trigger={} stalled_ms={stalled_ms} callbacks={callbacks_processed} new_gen={new_gen}",
                                    trigger.kind_str()
                                ),
                            },
                            started_at.elapsed().as_millis() as u64,
                        ),
                        None => (format!("trigger=unknown new_gen={new_gen}"), 0),
                    };
                    logger.info(
                        "io_recovery",
                        &format!(
                            "completed {trigger_desc} elapsed_ms={elapsed_ms} callbacks={} clock_mode={:?}",
                            recovered_stats.callbacks_processed, recovered_stats.clock_mode
                        ),
                    );
                    io_stall_monitor.reset(
                        new_gen,
                        recovered_stats.callbacks_processed,
                        Instant::now(),
                    );
                    io_driver_opt = Some(recovered_driver);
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
            && let Some(driver) = io_driver_opt.as_ref()
        {
            let stats = driver.stats();
            if let Some(trigger) = io_stall_monitor.evaluate_with_reason(
                stats.clock_mode,
                stats.callbacks_processed,
                crate::io::coreaudio_restart_generation(),
                Instant::now(),
                false,
            ) && let Some(driver) = io_driver_opt.take()
            {
                pending_recovery = Some((trigger, Instant::now()));
                io_restart_rx = Some(spawn_io_restart(driver, runtime.config().clone()));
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
            history: &telemetry_history,
        };
        let _ = server.poll(|req| {
            handle_ipc_request(
                path,
                &mut runtime,
                io_driver_opt.as_mut(),
                req,
                &stop_flag,
                &telemetry_ctx,
                &mut logger,
                &mut recent_io_warnings,
            )
        });
        if let Some(ref bridge) = local_bridge {
            let _ = bridge.poll(|req| {
                handle_ipc_request(
                    path,
                    &mut runtime,
                    io_driver_opt.as_mut(),
                    req,
                    &stop_flag,
                    &telemetry_ctx,
                    &mut logger,
                    &mut recent_io_warnings,
                )
            });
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
                    &mut logger,
                );
            }
        }

        let current_config_mtime = file_mtime(path);
        let current_snap_mtime =
            active_snapshot_path(path, runtime.config()).and_then(|p| file_mtime(&p));
        if current_config_mtime != last_config_mtime || current_snap_mtime != last_snap_mtime {
            last_config_mtime = current_config_mtime;
            last_snap_mtime = current_snap_mtime;
            pending_reload_at = Some(Instant::now() + Duration::from_millis(50));
        }

        if let Some(deadline) = pending_reload_at
            && Instant::now() >= deadline
        {
            pending_reload_at = None;
            if let Err(err) =
                reload_from_disk(path, &mut runtime, io_driver_opt.as_mut(), &mut logger)
            {
                logger.warn("hot_reload", &format!("ignored: {err}"));
            } else if runtime.config().obs_websocket != last_obs_config {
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
        }

        let wait_timeout = compute_daemon_wait_timeout(pending_reload_at, Instant::now());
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

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn compute_daemon_wait_timeout(pending_reload_at: Option<Instant>, now: Instant) -> Duration {
    match pending_reload_at {
        Some(deadline) => deadline
            .saturating_duration_since(now)
            .min(crate::engine::DEFAULT_DAEMON_WAIT_TIMEOUT),
        None => crate::engine::DEFAULT_DAEMON_WAIT_TIMEOUT,
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn reload_from_disk(
    path: &Path,
    runtime: &mut AudioEngineRuntime,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    logger: &mut DaemonLogger,
) -> HostResult<()> {
    let text = fs::read_to_string(path)?;
    let next = VoxidConfig::from_toml_str(&text)
        .map_err(|e| crate::engine::EngineError::InvalidConfig(e.to_string()))?;
    crate::engine::commit_config_on_runtime(runtime, next, io_driver)?;
    logger.sync_from_config(runtime.config());
    for warning in runtime.take_backend_warnings() {
        logger.warn("backend", &warning);
    }
    Ok(())
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn active_snapshot_path(config_path: &Path, config: &VoxidConfig) -> Option<PathBuf> {
    let id = config.active_snapshot.as_deref()?;
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    Some(parent.join("snapshots").join(format!("{id}.toml")))
}

/// Runs the headless audio engine daemon on Windows using
/// [`crate::backend::WindowsVirtualAudioBackend`].
#[cfg(target_os = "windows")]
pub fn run_headless_daemon(path: &Path, hooks: HeadlessDaemonHooks) -> HostResult<()> {
    let config = crate::fs::load_config(path)?
        .ok_or_else(|| format!("config file {} does not exist", path.display()))?;

    let mut logger = DaemonLogger::open(&config);
    let mut runtime = AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon)?;
    let (backend, warning) = crate::backend::WindowsVirtualAudioBackend::open_default();
    if let Some(w) = warning {
        logger.warn("backend", &w);
        runtime.push_backend_warning(w);
    }
    runtime.attach_virtual_backend(Box::new(backend));
    for w in runtime.take_backend_warnings() {
        logger.warn("backend", &w);
    }
    let mut startup_file_warnings = Vec::new();
    for (id, err) in runtime.load_file_sources(&SymphoniaAudioDecoder) {
        let msg = format!("failed to load audio file for `{id}`: {err}");
        logger.warn("file_source", &msg);
        startup_file_warnings.push(msg);
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    (hooks.install_stop_handler)(Arc::clone(&stop_flag))?;

    logger.info(
        "daemon",
        &format!(
            "running headless pid={} inputs={} outputs={} sample_rate={} log_path={}",
            std::process::id(),
            runtime.config().inputs.len(),
            runtime.config().outputs.len(),
            runtime.config().audio.sample_rate,
            logger.log_path_display(),
        ),
    );
    {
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

    while !stop_flag.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(10));
    }

    let _ = runtime.drain_returned_clips();
    runtime.stop();
    logger.info("daemon", "stopped reason=shutdown");
    Ok(())
}

#[cfg(all(test, unix, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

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
