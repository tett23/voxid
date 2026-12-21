//! Engine daemon runner, hot-reload watcher, and local IPC client routing
//! for `voxid` CLI (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::collections::VecDeque;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::fs;
#[cfg(any(unix, target_os = "windows"))]
use std::io::{IsTerminal, Write};
use std::path::Path;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::path::PathBuf;
#[cfg(any(unix, target_os = "windows"))]
use std::sync::Arc;
#[cfg(any(unix, target_os = "windows"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(unix, target_os = "windows"))]
use std::time::Duration;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::time::{Instant, SystemTime};

use clap::{Subcommand, ValueEnum};
use voxid::config::{InputSoloMode, VoxidConfig};
use voxid::edit::{self, DeviceKind};
use voxid::engine::IpcRequest;
#[cfg(any(unix, target_os = "windows"))]
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
#[cfg(all(unix, not(target_arch = "wasm32")))]
use voxid::engine::{
    EngineCommand, EngineError, IoDiagnosticsSnapshot, IpcResponse, RuntimeLock,
    default_runtime_dir, send_ipc_request, socket_file_path,
};
use voxid::file_source::SymphoniaAudioDecoder;
use voxid::fs as vfs;
#[cfg(not(target_arch = "wasm32"))]
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid::mixer::SoloMode;
use voxid::telemetry::AudioEngineStatus;

pub type CliResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, Subcommand)]
pub enum MonitorCommand {
    #[command(about = "Set the physical monitor output device")]
    Set {
        #[arg(help = "Physical monitor output device name")]
        device: String,
    },
    #[command(about = "Disable physical monitor output")]
    Clear,
}

#[derive(Debug, Subcommand)]
pub enum BusCommand {
    #[command(about = "Set output bus master gain in dB")]
    Gain {
        #[arg(long, help = "Output bus id")]
        id: String,
        #[arg(long, allow_negative_numbers = true, help = "Master gain in dB")]
        db: f32,
    },
    #[command(about = "Mute an output bus")]
    Mute {
        #[arg(long, help = "Output bus id")]
        id: String,
    },
    #[command(about = "Unmute an output bus")]
    Unmute {
        #[arg(long, help = "Output bus id")]
        id: String,
    },
    #[command(about = "Toggle monitor routing for an output bus")]
    Monitor {
        #[arg(long, help = "Output bus id")]
        id: String,
        #[arg(value_enum, help = "Enable or disable monitoring")]
        state: ToggleState,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ToggleState {
    On,
    Off,
}

impl ToggleState {
    #[must_use]
    pub const fn as_bool(self) -> bool {
        match self {
            Self::On => true,
            Self::Off => false,
        }
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn prepare_daemon_io_driver(
    block_frames: usize,
    virtual_shm_arena: Option<&Arc<voxid::backend::ShmArena>>,
    #[cfg(target_os = "linux")] virtual_ring_arena: Option<&Arc<voxid::backend::VirtualRingArena>>,
    #[cfg(target_os = "linux")] virtual_device_ids: &std::collections::BTreeMap<
        (voxid::backend::DeviceDirection, String),
        voxid::backend::DeviceId,
    >,
) -> PlatformAudioIoDriver {
    let mut driver = PlatformAudioIoDriver::new(block_frames);
    if let Some(arena) = virtual_shm_arena {
        driver.set_virtual_shm_arena(Arc::clone(arena));
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(arena) = virtual_ring_arena {
            driver.set_virtual_ring_arena(Arc::clone(arena));
        }
        driver.set_virtual_device_ids(virtual_device_ids.clone());
    }
    driver
}

#[cfg(any(unix, target_os = "windows"))]
struct DaemonLogger {
    writer: Option<voxid::diagnostics::DiagnosticLogWriter>,
    generated_bridge_token: Option<String>,
}

#[cfg(any(unix, target_os = "windows"))]
impl DaemonLogger {
    fn open(config: &VoxidConfig) -> Self {
        let mirror_stderr = std::io::stderr().is_terminal();
        let secrets = voxid::diagnostics::collect_config_secrets(config, None);
        let policy = voxid::diagnostics::LogRotationPolicy::from(&config.logging);
        let Some(paths) = voxid::diagnostics::default_daemon_log_paths(Some(&config.logging))
        else {
            eprintln!("voxid: warning: diagnostic log disabled (could not resolve log directory)");
            return Self {
                writer: None,
                generated_bridge_token: None,
            };
        };
        match voxid::diagnostics::DiagnosticLogWriter::open(paths, policy, secrets, mirror_stderr) {
            Ok(writer) => Self {
                writer: Some(writer),
                generated_bridge_token: None,
            },
            Err(err) => {
                eprintln!(
                    "voxid: warning: failed to initialize diagnostic log writer: {err}; falling back to stderr"
                );
                Self {
                    writer: None,
                    generated_bridge_token: None,
                }
            }
        }
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    fn rotate_bootstrap_if_needed(&mut self) {
        let Some(writer) = self.writer.as_ref() else {
            return;
        };
        match writer.rotate_bootstrap_if_needed() {
            Ok(Some(rot)) => {
                self.info(
                    "bootstrap",
                    &format!(
                        "rotated daemon-bootstrap.log to {} (stdout_redir={}, stderr_redir={})",
                        rot.backup_path.display(),
                        rot.redirected_stdout,
                        rot.redirected_stderr
                    ),
                );
            }
            Ok(None) => {}
            Err(err) => {
                self.warn(
                    "bootstrap",
                    &format!("failed to rotate daemon-bootstrap.log: {err}"),
                );
            }
        }
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    fn set_generated_bridge_token(&mut self, token: String, config: &VoxidConfig) {
        self.generated_bridge_token = Some(token);
        self.sync_from_config(config);
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    fn sync_from_config(&mut self, config: &VoxidConfig) {
        let secrets = voxid::diagnostics::collect_config_secrets(
            config,
            self.generated_bridge_token.as_deref(),
        );
        let policy = voxid::diagnostics::LogRotationPolicy::from(&config.logging);
        if let Some(writer) = self.writer.as_mut() {
            writer.set_secrets(secrets);
            writer.set_policy(policy);
        }
    }

    fn log(&mut self, level: voxid::diagnostics::DiagLogLevel, component: &str, message: &str) {
        if let Some(writer) = self.writer.as_mut() {
            if let Err(err) = writer.write_record(level, component, message) {
                let mut stderr = std::io::stderr().lock();
                let _ = writeln!(stderr, "voxid: warning: diagnostic log write failed: {err}");
                let _ = writeln!(stderr, "voxid: {component}: {message}");
            }
        } else {
            let mut stderr = std::io::stderr().lock();
            let _ = match level {
                voxid::diagnostics::DiagLogLevel::Info => {
                    writeln!(stderr, "voxid: {message}")
                }
                voxid::diagnostics::DiagLogLevel::Warn => {
                    writeln!(stderr, "voxid: warning: {message}")
                }
                voxid::diagnostics::DiagLogLevel::Error => {
                    writeln!(stderr, "voxid: error: {message}")
                }
            };
        }
    }

    fn info(&mut self, component: &str, message: &str) {
        self.log(voxid::diagnostics::DiagLogLevel::Info, component, message);
    }

    fn warn(&mut self, component: &str, message: &str) {
        self.log(voxid::diagnostics::DiagLogLevel::Warn, component, message);
    }

    fn log_path_display(&self) -> String {
        self.writer.as_ref().map_or_else(
            || "<disabled>".to_string(),
            |w| w.paths().main_log.display().to_string(),
        )
    }
}

/// Runs the headless audio engine daemon (`voxid run [--foreground]`),
/// holding `engine.lock`, serving `engine.sock`, and hot-reloading `config.toml`.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub fn run_daemon(path: &Path, _foreground: bool) -> CliResult<()> {
    let config = vfs::load_config(path)?
        .ok_or_else(|| format!("config file {} does not exist", path.display()))?;

    let mut logger = DaemonLogger::open(&config);
    logger.rotate_bootstrap_if_needed();

    let hal_dir = std::env::var_os("VOXID_HAL_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(voxid::driver::HAL_PLUGIN_DIR));
    let driver_status = voxid::driver::inspect::collect_status(
        voxid::driver::Platform::current(),
        &hal_dir,
        &voxid::driver::inspect::SystemMicrophonePermissionProvider,
        &voxid::driver::inspect::SystemAudioPermissionDetector,
        voxid::driver::inspect::inspect_pipewire_status(),
    );
    let preflight = voxid::driver::evaluate_preflight(&driver_status, &config);
    for warning in &preflight.warnings {
        logger.warn(
            "preflight",
            &voxid::driver::format_preflight_warning(warning),
        );
    }

    let runtime_dir = default_runtime_dir();
    let _lock = RuntimeLock::acquire(&runtime_dir)?;
    let sock_path = socket_file_path(&runtime_dir);
    let server = voxid::engine::IpcServer::bind(&sock_path)?;

    let telemetry_spec = std::env::var("VOXID_TELEMETRY_SHM_NAME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(
            || voxid::engine::default_telemetry_shm_name(voxid::engine::current_euid()),
        );
    let mut telemetry_writer = match voxid::engine::TelemetryShmWriter::create_from_spec(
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
    let mut telemetry_history = voxid::engine::TelemetryHistoryBuffer::new(
        initial_epoch,
        voxid::engine::TELEMETRY_SHM_CAPACITY,
    );

    let local_bridge = if config.local_bridge.enabled {
        let bridge = voxid::engine::LocalBridgeServer::start_with_token(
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

    let mut obs_client = match voxid::engine::ObsWebSocketClient::start(&config.obs_websocket) {
        Ok(client) => client,
        Err(err) => {
            logger.warn("obs_ws", &format!("OBS WebSocket client disabled: {err}"));
            None
        }
    };
    let mut last_obs_config = config.obs_websocket.clone();

    let mut runtime = AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon)?;
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut virtual_shm_arena: Option<Arc<voxid::backend::ShmArena>> = None;
    #[cfg(target_os = "macos")]
    {
        match voxid::backend::MacOsShmAudioBackend::open_default() {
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
        let (backend, warning) = voxid_pipewire::linux::PipeWireBackend::open_default();
        let arena = backend.virtual_ring_arena();
        if let Some(w) = warning {
            logger.warn("backend", &w);
            runtime.push_backend_warning(w);
        }
        runtime.attach_virtual_backend(Box::new(backend));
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
    voxid::io_macos::ensure_service_restarted_listener_registered();
    let initial_stats = io_driver.stats();
    let mut io_driver_opt = Some(io_driver);
    let mut io_restart_rx: Option<std::sync::mpsc::Receiver<CliIoRestartOutcome>> = None;
    let mut pending_recovery: Option<(voxid::diagnostics::IoRecoveryTrigger, Instant)> = None;
    let mut io_stall_monitor = voxid::io::IoStallMonitor::new(
        cli_coreaudio_restart_generation(),
        initial_stats.callbacks_processed,
        Instant::now(),
    );
    let mut metrics_tracker = voxid::diagnostics::DiagnosticMetricsTracker::new(
        voxid::diagnostics::IoDiagnosticSnapshot::from_driver_stats(initial_stats),
    );
    let mut last_metrics_eval_at = Instant::now();
    let mut recent_io_warnings: VecDeque<String> = VecDeque::new();
    for warning in startup_file_warnings {
        push_recent_io_warning(&mut recent_io_warnings, warning);
    }

    let stop_flag = Arc::new(AtomicBool::new(false));
    let signal_flag = Arc::clone(&stop_flag);
    ctrlc::set_handler(move || {
        signal_flag.store(true, Ordering::SeqCst);
    })?;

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
                        push_recent_io_warning(&mut recent_io_warnings, warning.clone());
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
                    let new_gen = cli_coreaudio_restart_generation();
                    let (trigger_desc, elapsed_ms) = match recovery_info {
                        Some((trigger, started_at)) => (
                            match trigger {
                                voxid::diagnostics::IoRecoveryTrigger::CoreAudioGenerationBump {
                                    from,
                                    to,
                                } => format!(
                                    "trigger={} old_gen={from} new_gen={to}",
                                    trigger.kind_str()
                                ),
                                voxid::diagnostics::IoRecoveryTrigger::CallbackStall {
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
                cli_coreaudio_restart_generation(),
                Instant::now(),
                false,
            ) && let Some(driver) = io_driver_opt.take()
            {
                pending_recovery = Some((trigger, Instant::now()));
                io_restart_rx = Some(spawn_cli_io_restart(driver, runtime.config().clone()));
            }
        }

        drain_io_driver_warnings(io_driver_opt.as_mut(), &mut recent_io_warnings, &mut logger);

        let metrics_interval = Duration::from_millis(runtime.config().logging.metrics_interval_ms);
        if last_metrics_eval_at.elapsed() >= metrics_interval {
            last_metrics_eval_at = Instant::now();
            if let Some(driver) = io_driver_opt.as_mut() {
                drain_io_driver_warnings(Some(driver), &mut recent_io_warnings, &mut logger);
                let snap =
                    voxid::diagnostics::IoDiagnosticSnapshot::from_driver_stats(driver.stats());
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
                obs_client = match voxid::engine::ObsWebSocketClient::start(&last_obs_config) {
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
            .min(voxid::engine::DEFAULT_DAEMON_WAIT_TIMEOUT),
        None => voxid::engine::DEFAULT_DAEMON_WAIT_TIMEOUT,
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
struct CliIoRestartOutcome {
    driver: PlatformAudioIoDriver,
    restored_graph: Option<voxid::engine::AudioGraph>,
    warnings: Vec<String>,
}

#[cfg(target_os = "macos")]
fn cli_coreaudio_restart_generation() -> u64 {
    voxid::io_macos::coreaudio_service_restart_generation()
}

#[cfg(all(unix, not(target_arch = "wasm32"), not(target_os = "macos")))]
fn cli_coreaudio_restart_generation() -> u64 {
    0
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn spawn_cli_io_restart(
    mut driver: PlatformAudioIoDriver,
    config: VoxidConfig,
) -> std::sync::mpsc::Receiver<CliIoRestartOutcome> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut warnings = Vec::new();
        let mut restored_graph = None;
        if let Ok(Some(graph)) = driver.stop() {
            #[cfg(target_os = "macos")]
            let device_ready = voxid::io_macos::wait_for_default_output_device().is_some();
            #[cfg(not(target_os = "macos"))]
            let device_ready = true;

            if device_ready {
                let outcome =
                    driver.start_with_config_and_fallback(graph, &config, "audio driver recovery");
                warnings.extend(outcome.warnings);
                restored_graph = outcome.unrecovered_graph;
            } else {
                warnings.push(
                    "coreaudiod restart wait timed out; falling back to timer mode".to_string(),
                );
                if let Err((unrecovered, fb_err)) = driver.start_timer_fallback(graph, &config) {
                    warnings.push(format!("audio timer fallback failed ({fb_err})"));
                    restored_graph = Some(unrecovered);
                }
                warnings.extend(driver.take_warnings());
            }
        }
        let _ = tx.send(CliIoRestartOutcome {
            driver,
            restored_graph,
            warnings,
        });
    });
    rx
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
struct DaemonTelemetryContext<'a> {
    shm_name: Option<&'a str>,
    history: &'a voxid::engine::TelemetryHistoryBuffer,
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn merge_io_driver_stats(
    mut status: AudioEngineStatus,
    io_driver_state: Option<(voxid::io::IoDriverStats, bool)>,
) -> AudioEngineStatus {
    if let Some((stats, is_running)) = io_driver_state {
        status.clock_mode = stats.clock_mode;
        if !is_running {
            status.running = false;
        }
        if stats.latency_metrics.actual_buffer_frames > 0 {
            status.latency_metrics = stats.latency_metrics;
            status.block_size_frames = stats.latency_metrics.actual_buffer_frames;
            status.estimated_latency_ms = stats
                .latency_metrics
                .total_latency_ms(status.sample_rate_hz);
        }
    }
    status
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
const MAX_RECENT_IO_WARNINGS: usize = 32;

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn push_recent_io_warning(buf: &mut VecDeque<String>, warning: String) {
    if buf.len() >= MAX_RECENT_IO_WARNINGS {
        buf.pop_front();
    }
    buf.push_back(warning);
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn is_unexpected_timer_fallback(stats: voxid::io::IoDriverStats, config: &VoxidConfig) -> bool {
    if stats.clock_mode != voxid::telemetry::IoClockMode::TimerFallback {
        return false;
    }
    voxid::io::select_clock_plan_with_resolver(config, |_| None).mode
        != voxid::telemetry::IoClockMode::TimerFallback
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn drain_io_driver_warnings(
    io_driver: Option<&mut PlatformAudioIoDriver>,
    recent_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) -> usize {
    let Some(driver) = io_driver else {
        return 0;
    };
    let warnings = driver.take_warnings();
    let count = warnings.len();
    for warning in warnings {
        logger.warn("io", &warning);
        push_recent_io_warning(recent_warnings, warning);
    }
    count
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn should_clear_recent_io_warnings(
    had_new_warnings: bool,
    stats: Option<voxid::io::IoDriverStats>,
    config: &VoxidConfig,
) -> bool {
    if had_new_warnings {
        return false;
    }
    let Some(stats) = stats else {
        return false;
    };
    stats.faulted_slots == 0 && !is_unexpected_timer_fallback(stats, config)
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn maybe_clear_recent_io_warnings_after_restart(
    driver: &mut PlatformAudioIoDriver,
    config: &VoxidConfig,
    outcome_warnings: &[String],
    recent_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) {
    let post_count = drain_io_driver_warnings(Some(driver), recent_warnings, logger);
    let had_new_warnings = !outcome_warnings.is_empty() || post_count > 0;
    let stats = driver.stats();
    if should_clear_recent_io_warnings(had_new_warnings, Some(stats), config) {
        recent_warnings.clear();
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn maybe_clear_recent_io_warnings_after_commit(
    runtime: &mut AudioEngineRuntime,
    mut io_driver: Option<&mut PlatformAudioIoDriver>,
    recent_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) {
    let backend_warnings = runtime.take_backend_warnings();
    let backend_count = backend_warnings.len();
    for warning in backend_warnings {
        logger.warn("backend", &warning);
        push_recent_io_warning(recent_warnings, warning);
    }
    let io_count = drain_io_driver_warnings(io_driver.as_deref_mut(), recent_warnings, logger);
    let stats = io_driver.as_deref().map(AudioIoDriver::stats);
    if should_clear_recent_io_warnings(
        backend_count > 0 || io_count > 0 || !runtime.file_source_faults().is_empty(),
        stats,
        runtime.config(),
    ) {
        recent_warnings.clear();
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn build_io_diagnostics_snapshot(
    runtime: &AudioEngineRuntime,
    io_driver: Option<&PlatformAudioIoDriver>,
    recent_warnings: &VecDeque<String>,
) -> IoDiagnosticsSnapshot {
    let (clock_mode, faulted_slots, capture_stream_metrics, mut faulted_devices) = io_driver
        .map_or_else(
            || {
                (
                    voxid::telemetry::IoClockMode::default(),
                    0,
                    Vec::new(),
                    Vec::new(),
                )
            },
            |driver| {
                let stats = driver.stats();
                (
                    stats.clock_mode,
                    stats.faulted_slots,
                    driver.capture_stream_metrics().to_vec(),
                    driver.faulted_devices().to_vec(),
                )
            },
        );
    for entry in runtime.file_source_faults() {
        faulted_devices
            .retain(|e| !(e.device_id == entry.device_id && e.source_kind == entry.source_kind));
        faulted_devices.push(entry.clone());
    }
    IoDiagnosticsSnapshot {
        clock_mode,
        faulted_slots,
        recent_warnings: recent_warnings.iter().cloned().collect(),
        capture_stream_metrics,
        faulted_devices,
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
#[allow(clippy::too_many_arguments)]
fn handle_ipc_request(
    config_path: &Path,
    runtime: &mut AudioEngineRuntime,
    mut io_driver: Option<&mut PlatformAudioIoDriver>,
    req: IpcRequest,
    stop_flag: &AtomicBool,
    telemetry: &DaemonTelemetryContext<'_>,
    logger: &mut DaemonLogger,
    recent_io_warnings: &mut VecDeque<String>,
) -> IpcResponse {
    if let Some(resp) = runtime.handle_bgm_se_ipc_request(&req) {
        return resp;
    }
    match req {
        IpcRequest::Hello { protocol_version } => voxid::engine::negotiate_hello_response(
            protocol_version,
            telemetry.shm_name.map(str::to_string),
            runtime.config_revision(),
        ),
        IpcRequest::PollTelemetry {
            epoch,
            since_seq,
            max_buckets,
        } => {
            let (cur_epoch, latest_seq, buckets) =
                telemetry.history.poll(epoch, since_seq, max_buckets);
            IpcResponse::TelemetryBatch {
                epoch: cur_epoch,
                latest_seq,
                buckets,
            }
        }
        IpcRequest::Status => IpcResponse::Status(merge_io_driver_stats(
            runtime.status(),
            io_driver.as_ref().map(|d| (d.stats(), d.is_running())),
        )),
        IpcRequest::DevicesList { .. } => IpcResponse::Config(runtime.config().clone()),
        IpcRequest::DevicesGain { id, db } => {
            if !db.is_finite() {
                return IpcResponse::Error {
                    code: "invalid_gain".to_string(),
                    message: format!("gain must be finite, got {db}"),
                };
            }
            if let Some(input_id) = runtime.input_id(&id) {
                if let Err(err) = runtime.send_command(EngineCommand::SetInputGainDb {
                    id: input_id,
                    gain_db: db,
                }) {
                    return engine_err_response(err);
                }
            } else if let Some(bus_id) = runtime.bus_id(&id)
                && let Err(err) = runtime.send_command(EngineCommand::SetBusGainDb {
                    id: bus_id,
                    gain_db: db,
                })
            {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesPan { id, pan } => {
            if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
                return IpcResponse::Error {
                    code: "invalid_pan".to_string(),
                    message: format!("pan must be finite and within -1.0..=1.0, got {pan}"),
                };
            }
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputPan {
                id: input_id,
                pan: pan * 100.0,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesMute { id, kind, muted } => {
            let cmd = match kind.as_deref() {
                Some("input") => {
                    runtime
                        .input_id(&id)
                        .map(|input_id| EngineCommand::SetInputMute {
                            id: input_id,
                            muted,
                        })
                }
                Some("output") => runtime
                    .bus_id(&id)
                    .map(|bus_id| EngineCommand::SetBusMute { id: bus_id, muted }),
                _ => runtime
                    .input_id(&id)
                    .map(|input_id| EngineCommand::SetInputMute {
                        id: input_id,
                        muted,
                    })
                    .or_else(|| {
                        runtime
                            .bus_id(&id)
                            .map(|bus_id| EngineCommand::SetBusMute { id: bus_id, muted })
                    }),
            };
            let Some(cmd) = cmd else {
                return IpcResponse::Error {
                    code: "device_not_found".to_string(),
                    message: format!("no device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(cmd) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesSolo { id, solo } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            let mode = match solo {
                InputSoloMode::Off => SoloMode::Off,
                InputSoloMode::Pfl => SoloMode::Pfl,
                InputSoloMode::Afl => SoloMode::Afl,
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputSolo {
                id: input_id,
                solo: mode,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesPhase { id, phase_invert } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputPhaseInvert {
                id: input_id,
                phase_invert,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesDelay { id, ms } => {
            if !ms.is_finite() || !(0.0..=500.0).contains(&ms) {
                return IpcResponse::Error {
                    code: "invalid_delay_ms".to_string(),
                    message: format!("delay_ms must be finite and within 0.0..=500.0, got {ms}"),
                };
            }
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputDelayMs {
                id: input_id,
                delay_ms: ms,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::DevicesBypass { id, bypass } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "input_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetInputBypass {
                id: input_id,
                bypass,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::GroupGain { id, db } => {
            if !db.is_finite() {
                return IpcResponse::Error {
                    code: "invalid_gain".to_string(),
                    message: format!("gain must be finite, got {db}"),
                };
            }
            let Some(group_id) = runtime.group_id(&id) else {
                return IpcResponse::Error {
                    code: "group_not_found".to_string(),
                    message: format!("no group with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetGroupGainDb {
                id: group_id,
                gain_db: db,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::GroupEnabled { id, enabled } => {
            let Some(group_id) = runtime.group_id(&id) else {
                return IpcResponse::Error {
                    code: "group_not_found".to_string(),
                    message: format!("no group with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetGroupEnabled {
                id: group_id,
                enabled,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::GroupSolo { id, solo } => {
            let Some(group_id) = runtime.group_id(&id) else {
                return IpcResponse::Error {
                    code: "group_not_found".to_string(),
                    message: format!("no group with id `{id}`"),
                };
            };
            if let Err(err) =
                runtime.send_command(EngineCommand::SetGroupSolo { id: group_id, solo })
            {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::SendSet {
            input_id,
            output_id,
            level_db,
            ..
        } => {
            if !level_db.is_finite() {
                return IpcResponse::Error {
                    code: "invalid_gain".to_string(),
                    message: format!("send level must be finite, got {level_db}"),
                };
            }
            if runtime.input_id(&input_id).is_none() || runtime.bus_id(&output_id).is_none() {
                return IpcResponse::Error {
                    code: "send_target_not_found".to_string(),
                    message: format!("unknown send endpoint `{input_id}` -> `{output_id}`"),
                };
            }
            match reload_from_disk(config_path, runtime, io_driver.as_deref_mut(), logger) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => IpcResponse::Error {
                    code: "reload_failed".to_string(),
                    message: err.to_string(),
                },
            }
        }
        IpcRequest::BusGain { id, db } => {
            if !db.is_finite() {
                return IpcResponse::Error {
                    code: "invalid_gain".to_string(),
                    message: format!("gain must be finite, got {db}"),
                };
            }
            let Some(bus_id) = runtime.bus_id(&id) else {
                return IpcResponse::Error {
                    code: "bus_not_found".to_string(),
                    message: format!("no output bus with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetBusGainDb {
                id: bus_id,
                gain_db: db,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::BusMute { id, muted } => {
            let Some(bus_id) = runtime.bus_id(&id) else {
                return IpcResponse::Error {
                    code: "bus_not_found".to_string(),
                    message: format!("no output bus with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetBusMute { id: bus_id, muted })
            {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::SnapshotApply { .. }
        | IpcRequest::ProfileUse { .. }
        | IpcRequest::ReloadConfig => {
            match reload_from_disk(config_path, runtime, io_driver.as_deref_mut(), logger) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => IpcResponse::Error {
                    code: "reload_failed".to_string(),
                    message: err.to_string(),
                },
            }
        }
        IpcRequest::CommitConfig { config } => {
            match voxid::engine::commit_config_on_runtime(
                runtime,
                *config,
                io_driver.as_deref_mut(),
            ) {
                Ok(_plan) => {
                    logger.sync_from_config(runtime.config());
                    maybe_clear_recent_io_warnings_after_commit(
                        runtime,
                        io_driver,
                        recent_io_warnings,
                        logger,
                    );
                    IpcResponse::Config(runtime.config().clone())
                }
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::LiveCommit(payload) => {
            match voxid::engine::apply_live_commit_on_runtime(
                runtime,
                &payload,
                io_driver.as_deref_mut(),
            ) {
                Ok(Ok(ack)) => {
                    logger.sync_from_config(runtime.config());
                    for warning in runtime.take_backend_warnings() {
                        logger.warn("backend", &warning);
                    }
                    IpcResponse::Ack(ack)
                }
                Ok(Err(mismatch)) => IpcResponse::RevisionMismatch(mismatch),
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::MonitorSet { device } => {
            if let Err(err) = runtime.send_command(EngineCommand::SetMonitorDevice(device)) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::BusMonitor { id, enabled } => {
            let Some(bus_id) = runtime.bus_id(&id) else {
                return IpcResponse::Error {
                    code: "bus_not_found".to_string(),
                    message: format!("no output bus with id `{id}`"),
                };
            };
            if let Err(err) = runtime.send_command(EngineCommand::SetBusMonitor {
                id: bus_id,
                monitor: enabled,
            }) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime, io_driver, logger);
            IpcResponse::Ok
        }
        IpcRequest::Shutdown => {
            stop_flag.store(true, Ordering::SeqCst);
            IpcResponse::Ok
        }
        IpcRequest::GetConfig => IpcResponse::Config(runtime.config().clone()),
        IpcRequest::CatalogList => {
            let mut cat = voxid::catalog::NativeAudioSourceCatalog::new();
            match voxid::catalog::AudioSourceCatalog::snapshot(&mut cat) {
                Ok(snap) => IpcResponse::Catalog(snap),
                Err(err) => IpcResponse::Error {
                    code: "catalog_error".to_string(),
                    message: err.to_string(),
                },
            }
        }
        IpcRequest::InputTrigger { id } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "device_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            match runtime.send_command(EngineCommand::TriggerOneShot { id: input_id }) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::InputStop { id } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "device_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            match runtime.send_command(EngineCommand::StopFileSource { id: input_id }) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::InputLoopPlay { id, playing } => {
            let Some(input_id) = runtime.input_id(&id) else {
                return IpcResponse::Error {
                    code: "device_not_found".to_string(),
                    message: format!("no input device with id `{id}`"),
                };
            };
            match runtime.send_command(EngineCommand::SetLoopPlaying {
                id: input_id,
                playing,
            }) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::SendCommand(cmd) => match runtime.send_command(cmd) {
            Ok(()) => IpcResponse::Ok,
            Err(err) => engine_err_response(err),
        },
        IpcRequest::ProfilerStatus => IpcResponse::ProfilerReport(runtime.profiler_report(15)),
        IpcRequest::ProfilerControl { enabled, reset } => {
            runtime.set_profiler_enabled(enabled);
            if reset {
                runtime.reset_profiler();
            }
            IpcResponse::Ok
        }
        IpcRequest::ProfilerReport { top_n } => {
            IpcResponse::ProfilerReport(runtime.profiler_report(top_n))
        }
        IpcRequest::ProfilerTrace => IpcResponse::ProfilerTraceJson(runtime.profiler_trace_json()),
        IpcRequest::SetHowlingProtectionMode { mode } => {
            match runtime.send_command(EngineCommand::SetHowlingProtectionMode(mode)) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::ResetHowlingGuard => {
            match runtime.send_command(EngineCommand::ResetHowlingGuard) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::StartRecording { target } => {
            match runtime.start_recording(config_path, target) {
                Ok(_path) => IpcResponse::Status(runtime.status()),
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::StopRecording => match runtime.stop_recording() {
            Ok(_summary) => IpcResponse::Status(runtime.status()),
            Err(err) => engine_err_response(err),
        },
        IpcRequest::SetRecordingOutputDir { output_dir } => {
            match runtime.set_recording_output_dir(output_dir) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => engine_err_response(err),
            }
        }
        IpcRequest::IoDiagnostics => {
            drain_io_driver_warnings(io_driver.as_deref_mut(), recent_io_warnings, logger);
            IpcResponse::IoDiagnostics(build_io_diagnostics_snapshot(
                runtime,
                io_driver.as_deref(),
                recent_io_warnings,
            ))
        }
        IpcRequest::BgmPlay { .. }
        | IpcRequest::BgmStop { .. }
        | IpcRequest::BgmSwitch { .. }
        | IpcRequest::BgmSetFade { .. }
        | IpcRequest::SeEnqueue { .. }
        | IpcRequest::SeClearQueue { .. }
        | IpcRequest::SeQueueStatus { .. } => unreachable!("handled above"),
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn engine_err_response(err: EngineError) -> IpcResponse {
    IpcResponse::Error {
        code: "engine_error".to_string(),
        message: err.to_string(),
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn handle_daemon_obs_event(
    path: &Path,
    runtime: &mut AudioEngineRuntime,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    event: voxid::engine::ObsInboundEvent,
    logger: &mut DaemonLogger,
) {
    match event {
        voxid::engine::ObsInboundEvent::StateChanged(st) => {
            logger.info("obs_ws", &format!("state -> {}", st.label()));
        }
        voxid::engine::ObsInboundEvent::Warning { message } => {
            logger.warn("obs_ws", &message);
        }
        voxid::engine::ObsInboundEvent::Disconnected { reason } => {
            if runtime.config().obs_websocket.on_disconnect
                == voxid::config::ObsDisconnectPolicy::FallbackSnapshot
                && let Some(ref fb_id) = runtime.config().obs_websocket.fallback_snapshot
            {
                let fb_snap = match voxid::fs::load_snapshot(path, fb_id) {
                    Ok(s) => s,
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to load OBS fallback snapshot: {err}"),
                        );
                        return;
                    }
                };
                match voxid::engine::apply_obs_disconnect_policy(runtime.config(), Some(&fb_snap)) {
                    Ok(Some(desired)) => {
                        let crossfade_ms = runtime.config().obs_websocket.crossfade_ms;
                        if let Err(err) = voxid::engine::commit_config_on_runtime_with_crossfade(
                            runtime,
                            desired,
                            io_driver,
                            Some(crossfade_ms),
                        ) {
                            logger.warn(
                                "obs_ws",
                                &format!("OBS disconnect fallback ({reason}) failed: {err}"),
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("OBS disconnect policy ({reason}) failed: {err}"),
                        );
                    }
                }
            }
        }
        voxid::engine::ObsInboundEvent::ProgramSceneChanged { scene_name } => {
            let Some(binding) =
                voxid::engine::find_obs_scene_binding(&runtime.config().obs_websocket, &scene_name)
                    .cloned()
            else {
                logger.warn(
                    "obs_ws",
                    &format!("unbound OBS scene `{scene_name}`; keeping current preset"),
                );
                return;
            };
            let config_profile = match binding.config_profile_id {
                Some(ref cp_id) => match voxid::fs::load_config_profile(path, cp_id) {
                    Ok(cp) => Some(cp),
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to load OBS bound config profile `{cp_id}`: {err}"),
                        );
                        return;
                    }
                },
                None => None,
            };
            let snapshot = match binding.snapshot_id {
                Some(ref snap_id) => match voxid::fs::load_snapshot(path, snap_id) {
                    Ok(s) => Some(s),
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to load OBS bound snapshot `{snap_id}`: {err}"),
                        );
                        return;
                    }
                },
                None => None,
            };
            let profile = match binding.profile_id {
                Some(ref prof_id) => match voxid::fs::load_profile(path, prof_id) {
                    Ok(p) => Some(p),
                    Err(err) => {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to load OBS bound profile `{prof_id}`: {err}"),
                        );
                        return;
                    }
                },
                None => None,
            };
            match voxid::engine::apply_obs_scene_binding_with_config_profile(
                runtime.config(),
                &scene_name,
                config_profile.as_ref(),
                snapshot.as_ref(),
                profile.as_ref(),
            ) {
                Ok(Some(desired)) => {
                    let crossfade_ms = runtime.config().obs_websocket.crossfade_ms;
                    if let Err(err) = voxid::engine::commit_config_on_runtime_with_crossfade(
                        runtime,
                        desired,
                        io_driver,
                        Some(crossfade_ms),
                    ) {
                        logger.warn(
                            "obs_ws",
                            &format!("failed to apply OBS scene `{scene_name}`: {err}"),
                        );
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    logger.warn(
                        "obs_ws",
                        &format!("failed to build OBS scene `{scene_name}` config: {err}"),
                    );
                }
            }
        }
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn reload_from_disk(
    path: &Path,
    runtime: &mut AudioEngineRuntime,
    io_driver: Option<&mut PlatformAudioIoDriver>,
    logger: &mut DaemonLogger,
) -> CliResult<()> {
    let text = fs::read_to_string(path)?;
    let next = VoxidConfig::from_toml_str(&text)
        .map_err(|e| voxid::engine::EngineError::InvalidConfig(e.to_string()))?;
    voxid::engine::commit_config_on_runtime(runtime, next, io_driver)?;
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

/// Queries the running engine over IPC if available.
#[cfg(all(unix, not(target_arch = "wasm32")))]
#[must_use]
pub fn query_live_status() -> Option<AudioEngineStatus> {
    let sock = socket_file_path(&default_runtime_dir());
    match send_ipc_request(&sock, &IpcRequest::Status) {
        Ok(IpcResponse::Status(status)) => Some(status),
        _ => None,
    }
}

/// Queries the running engine over IPC if available.
#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
#[must_use]
pub fn query_live_status() -> Option<AudioEngineStatus> {
    None
}

/// Notifies a running engine (if any) after a config mutation.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub fn notify_live_engine(request: IpcRequest) -> CliResult<()> {
    let sock = socket_file_path(&default_runtime_dir());
    match send_ipc_request(&sock, &request) {
        Ok(IpcResponse::Ok)
        | Ok(IpcResponse::Hello { .. })
        | Ok(IpcResponse::TelemetryBatch { .. })
        | Ok(IpcResponse::Status(_))
        | Ok(IpcResponse::Config(_))
        | Ok(IpcResponse::Ack(_))
        | Ok(IpcResponse::Catalog(_))
        | Ok(IpcResponse::SeQueueStatus(_))
        | Ok(IpcResponse::ProfilerReport(_))
        | Ok(IpcResponse::ProfilerTraceJson(_))
        | Ok(IpcResponse::IoDiagnostics(_)) => Ok(()),
        Ok(IpcResponse::RevisionMismatch(mm)) => {
            Err(format!("config revision mismatch (current={})", mm.current_revision).into())
        }
        Ok(IpcResponse::Error { message, .. }) => Err(message.into()),
        Err(EngineError::NotRunning) => Ok(()),
        Err(err) => Err(err.into()),
    }
}

/// Notifies a running engine (if any) after a config mutation.
#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
pub fn notify_live_engine(_request: IpcRequest) -> CliResult<()> {
    Ok(())
}

/// Sends a live-only IPC command to the running engine, failing if not running.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub fn send_live_command(request: IpcRequest) -> CliResult<()> {
    let sock = socket_file_path(&default_runtime_dir());
    match send_ipc_request(&sock, &request) {
        Ok(IpcResponse::Ok)
        | Ok(IpcResponse::Hello { .. })
        | Ok(IpcResponse::TelemetryBatch { .. })
        | Ok(IpcResponse::Status(_))
        | Ok(IpcResponse::Config(_))
        | Ok(IpcResponse::Ack(_))
        | Ok(IpcResponse::Catalog(_))
        | Ok(IpcResponse::SeQueueStatus(_))
        | Ok(IpcResponse::ProfilerReport(_))
        | Ok(IpcResponse::ProfilerTraceJson(_))
        | Ok(IpcResponse::IoDiagnostics(_)) => Ok(()),
        Ok(IpcResponse::RevisionMismatch(mm)) => {
            Err(format!("config revision mismatch (current={})", mm.current_revision).into())
        }
        Ok(IpcResponse::Error { message, .. }) => Err(message.into()),
        Err(err) => Err(err.into()),
    }
}

/// Sends a live-only IPC command to the running engine.
#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
pub fn send_live_command(_request: IpcRequest) -> CliResult<()> {
    Err("live IPC is not supported on this target".into())
}

/// Runs the headless audio engine daemon (`voxid run [--foreground]`) on Windows
/// using [`voxid::backend::WindowsVirtualAudioBackend`].
#[cfg(target_os = "windows")]
pub fn run_daemon(path: &Path, _foreground: bool) -> CliResult<()> {
    let config = vfs::load_config(path)?
        .ok_or_else(|| format!("config file {} does not exist", path.display()))?;

    let mut logger = DaemonLogger::open(&config);
    let mut runtime = AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon)?;
    let (backend, warning) = voxid::backend::WindowsVirtualAudioBackend::open_default();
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
    let signal_flag = Arc::clone(&stop_flag);
    ctrlc::set_handler(move || {
        signal_flag.store(true, Ordering::SeqCst);
    })?;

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

/// Runs the headless audio engine daemon (`voxid run [--foreground]`).
#[cfg(not(any(all(unix, not(target_arch = "wasm32")), target_os = "windows")))]
pub fn run_daemon(_path: &Path, _foreground: bool) -> CliResult<()> {
    Err("headless daemon (`voxid run`) is not supported on this target".into())
}

/// Runs `voxid monitor <set|clear>`, persisting to `config.toml` and notifying the live engine.
pub fn run_monitor(path: &Path, command: MonitorCommand) -> CliResult<()> {
    let device = match command {
        MonitorCommand::Set { device } => Some(device),
        MonitorCommand::Clear => None,
    };
    crate::mixer_cmd::modify_and_sync(
        path,
        |config| {
            let mut next = config.clone();
            next.monitor_device = device.clone();
            Ok(next)
        },
        IpcRequest::MonitorSet {
            device: device.clone(),
        },
    )
}

/// Runs `voxid bus <gain|mute|unmute|monitor>`, persisting to `config.toml` and notifying the live engine.
pub fn run_bus(path: &Path, command: BusCommand) -> CliResult<()> {
    match command {
        BusCommand::Gain { id, db } => crate::mixer_cmd::modify_and_sync(
            path,
            |config| Ok(edit::set_bus_gain(config, &id, db)?),
            IpcRequest::BusGain { id: id.clone(), db },
        ),
        BusCommand::Mute { id } => crate::mixer_cmd::modify_and_sync(
            path,
            |config| Ok(edit::set_bus_mute(config, &id, true)?),
            IpcRequest::BusMute {
                id: id.clone(),
                muted: true,
            },
        ),
        BusCommand::Unmute { id } => crate::mixer_cmd::modify_and_sync(
            path,
            |config| Ok(edit::set_bus_mute(config, &id, false)?),
            IpcRequest::BusMute {
                id: id.clone(),
                muted: false,
            },
        ),
        BusCommand::Monitor { id, state } => {
            let enabled = state.as_bool();
            crate::mixer_cmd::modify_and_sync(
                path,
                |config| {
                    let mut next = config.clone();
                    let bus = next
                        .outputs
                        .iter_mut()
                        .find(|o| o.id == id)
                        .ok_or_else(|| edit::EditError::DeviceNotFound {
                            kind: Some(DeviceKind::Output),
                            id: id.clone(),
                        })?;
                    bus.monitor = enabled;
                    Ok(next)
                },
                IpcRequest::BusMonitor {
                    id: id.clone(),
                    enabled,
                },
            )
        }
    }
}

#[cfg(all(test, unix, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use voxid::backend::MacOsShmAudioBackend;

    #[test]
    fn adr0176_a5_compute_daemon_wait_timeout_caps_and_shrinks_for_reload_debounce() {
        let now = Instant::now();
        assert_eq!(
            compute_daemon_wait_timeout(None, now),
            voxid::engine::DEFAULT_DAEMON_WAIT_TIMEOUT
        );
        // Far-future deadline caps at DEFAULT_DAEMON_WAIT_TIMEOUT (10 ms).
        assert_eq!(
            compute_daemon_wait_timeout(Some(now + Duration::from_millis(50)), now),
            voxid::engine::DEFAULT_DAEMON_WAIT_TIMEOUT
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

    #[test]
    fn adr0173_i2_a1_prepare_daemon_io_driver_attaches_shared_arena() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let dir = PathBuf::from("/tmp").join(format!("vx173-cli-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let shm_path = dir.join("voxid-shm-cli-0173");
        let _ = fs::remove_file(&shm_path);

        let backend = MacOsShmAudioBackend::open_file(&shm_path).expect("open_file");
        let arena = backend.shared_arena();

        let driver_with_arena = prepare_daemon_io_driver(
            128,
            Some(&arena),
            #[cfg(target_os = "linux")]
            None,
            #[cfg(target_os = "linux")]
            &std::collections::BTreeMap::new(),
        );
        assert!(
            driver_with_arena
                .virtual_shm_arena()
                .is_some_and(|a| Arc::ptr_eq(a, &arena)),
            "prepare_daemon_io_driver must retain the provided shared ShmArena"
        );

        let driver_without_arena = prepare_daemon_io_driver(
            128,
            None,
            #[cfg(target_os = "linux")]
            None,
            #[cfg(target_os = "linux")]
            &std::collections::BTreeMap::new(),
        );
        assert!(
            driver_without_arena.virtual_shm_arena().is_none(),
            "prepare_daemon_io_driver(None) must leave virtual_shm_arena empty"
        );

        drop(arena);
        drop(backend);
        let _ = fs::remove_file(&shm_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn adr0180_i6_a4_merge_io_driver_stats_propagates_latency_and_clock_mode() {
        use voxid::io::IoDriverStats;
        use voxid::telemetry::{DeviceLatencyMetrics, IoClockMode};

        let base_metrics = DeviceLatencyMetrics {
            actual_buffer_frames: 512,
            ..Default::default()
        };
        let base = AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 512,
            estimated_latency_ms: base_metrics.total_latency_ms(48_000),
            latency_metrics: base_metrics,
            clock_mode: IoClockMode::TimerFallback,
            howling_mode: voxid::config::HowlingProtectionMode::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            config_revision: 3,
        };

        let measured = DeviceLatencyMetrics {
            actual_buffer_frames: 256,
            device_latency_frames: 48,
            safety_offset_frames: 16,
            graph_latency_frames: 128,
            input_device_latency_frames: 32,
            asrc_buffer_frames: 128,
        };
        let stats = IoDriverStats {
            clock_mode: IoClockMode::OutputCallbackDirect,
            latency_metrics: measured,
            ..IoDriverStats::default()
        };

        // Running driver with all 6 non-zero latency fields.
        let merged = merge_io_driver_stats(base.clone(), Some((stats, true)));
        assert!(merged.running);
        assert_eq!(merged.clock_mode, IoClockMode::OutputCallbackDirect);
        assert_eq!(merged.block_size_frames, 256);
        assert_eq!(merged.latency_metrics, measured);
        let expected_ms = measured.total_latency_ms(48_000);
        assert!((merged.estimated_latency_ms - expected_ms).abs() < 1e-4);
        assert!((merged.estimated_latency_ms - (608.0 * 1000.0 / 48_000.0)).abs() < 1e-3);

        // Stopped driver sets `running = false`.
        let stopped = merge_io_driver_stats(base.clone(), Some((stats, false)));
        assert!(!stopped.running);
        assert_eq!(stopped.clock_mode, IoClockMode::OutputCallbackDirect);
        assert_eq!(stopped.block_size_frames, 256);
        assert_eq!(stopped.latency_metrics, measured);

        // `actual_buffer_frames == 0` updates `clock_mode` only, preserving base metrics.
        let zero_buf_stats = IoDriverStats {
            clock_mode: IoClockMode::OutputCallbackDirect,
            latency_metrics: DeviceLatencyMetrics::default(),
            ..IoDriverStats::default()
        };
        let zero_buf = merge_io_driver_stats(base.clone(), Some((zero_buf_stats, true)));
        assert!(zero_buf.running);
        assert_eq!(zero_buf.clock_mode, IoClockMode::OutputCallbackDirect);
        assert_eq!(zero_buf.block_size_frames, 512);
        assert_eq!(zero_buf.latency_metrics, base_metrics);
        assert!((zero_buf.estimated_latency_ms - base.estimated_latency_ms).abs() < 1e-4);

        // `None` leaves status untouched.
        let none_merged = merge_io_driver_stats(base.clone(), None);
        assert_eq!(none_merged, base);
    }

    #[cfg(all(unix, not(target_arch = "wasm32")))]
    #[test]
    fn adr0192_i6_a2_recent_io_warnings_ring_cap_and_clear_rules() {
        use voxid::config::{OutputDevice, VoxidConfig};
        use voxid::io::IoDriverStats;
        use voxid::telemetry::IoClockMode;

        let mut buf = VecDeque::new();
        for i in 0..40 {
            push_recent_io_warning(&mut buf, format!("warn-{i}"));
        }
        assert_eq!(buf.len(), MAX_RECENT_IO_WARNINGS);
        assert_eq!(buf.front().map(String::as_str), Some("warn-8"));
        assert_eq!(buf.back().map(String::as_str), Some("warn-39"));

        let mut cfg = VoxidConfig {
            monitor_device: Some("System Default".to_string()),
            ..Default::default()
        };
        let mut out = OutputDevice::new("out-1", "Main");
        out.target_kind = voxid::config::OutputTargetKind::PhysicalDevice;
        out.monitor = true;
        cfg.outputs.push(out);

        let healthy_stats = IoDriverStats {
            clock_mode: IoClockMode::OutputCallbackDirect,
            faulted_slots: 0,
            ..IoDriverStats::default()
        };
        assert!(should_clear_recent_io_warnings(
            false,
            Some(healthy_stats),
            &cfg
        ));
        assert!(!should_clear_recent_io_warnings(
            true,
            Some(healthy_stats),
            &cfg
        ));
        assert!(!should_clear_recent_io_warnings(false, None, &cfg));

        let faulted_stats = IoDriverStats {
            faulted_slots: 1,
            ..healthy_stats
        };
        assert!(!should_clear_recent_io_warnings(
            false,
            Some(faulted_stats),
            &cfg
        ));

        let fallback_stats = IoDriverStats {
            clock_mode: IoClockMode::TimerFallback,
            ..healthy_stats
        };
        assert!(!should_clear_recent_io_warnings(
            false,
            Some(fallback_stats),
            &cfg
        ));
    }
}
