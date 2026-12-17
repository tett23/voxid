//! Engine daemon runner, hot-reload watcher, and local IPC client routing
//! for `voxid` CLI (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::fs;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::io::Write;
use std::path::Path;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::path::PathBuf;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::sync::Arc;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(all(unix, not(target_arch = "wasm32")))]
use std::time::{Duration, Instant, SystemTime};

use clap::{Subcommand, ValueEnum};
#[cfg(all(unix, not(target_arch = "wasm32")))]
use voxid::config::VoxidConfig;
use voxid::edit::{self, DeviceKind};
use voxid::engine::IpcRequest;
#[cfg(all(unix, not(target_arch = "wasm32")))]
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineError, IpcResponse, RuntimeLock, RuntimeMode,
    default_runtime_dir, send_ipc_request, socket_file_path,
};
use voxid::fs as vfs;
use voxid::ui_state::AudioEngineStatus;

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

/// Runs the headless audio engine daemon (`voxid run [--foreground]`),
/// holding `engine.lock`, serving `engine.sock`, and hot-reloading `config.toml`.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub fn run_daemon(path: &Path, _foreground: bool) -> CliResult<()> {
    let config = vfs::load_config(path)?
        .ok_or_else(|| format!("config file {} does not exist", path.display()))?;

    let hal_dir = std::env::var_os("VOXID_HAL_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(voxid::driver::HAL_PLUGIN_DIR));
    let driver_status = voxid::driver::inspect::collect_status(
        voxid::driver::Platform::current(),
        &hal_dir,
        &voxid::driver::inspect::SystemMicrophonePermissionProvider,
        voxid::driver::inspect::inspect_pipewire_status(),
    );
    let preflight = voxid::driver::evaluate_preflight(&driver_status, &config);
    for warning in &preflight.warnings {
        eprintln!("{}", voxid::driver::format_preflight_warning(warning));
    }

    let runtime_dir = default_runtime_dir();
    let _lock = RuntimeLock::acquire(&runtime_dir)?;
    let sock_path = socket_file_path(&runtime_dir);
    let server = voxid::engine::IpcServer::bind(&sock_path)?;

    let mut runtime = AudioEngineRuntime::new_in_process(config, RuntimeMode::HeadlessDaemon)?;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let signal_flag = Arc::clone(&stop_flag);
    ctrlc::set_handler(move || {
        signal_flag.store(true, Ordering::SeqCst);
    })?;

    {
        let mut out = std::io::stdout().lock();
        writeln!(
            out,
            "voxid: running headless with {} inputs and {} outputs at {} Hz (press Ctrl-C to stop)",
            runtime.config().inputs.len(),
            runtime.config().outputs.len(),
            runtime.config().audio.sample_rate
        )?;
        out.flush()?;
    }

    let mut last_config_mtime = file_mtime(path);
    let mut last_snap_mtime =
        active_snapshot_path(path, runtime.config()).and_then(|p| file_mtime(&p));
    let mut pending_reload_at: Option<Instant> = None;

    while !stop_flag.load(Ordering::SeqCst) {
        let _ = server.poll(|req| handle_ipc_request(path, &mut runtime, req, &stop_flag));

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
            if let Err(err) = reload_from_disk(path, &mut runtime) {
                eprintln!("voxid: hot-reload ignored: {err}");
            }
        }

        std::thread::sleep(Duration::from_millis(10));
    }

    runtime.stop();
    drop(server);
    println!("voxid: stopped");
    Ok(())
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn handle_ipc_request(
    config_path: &Path,
    runtime: &mut AudioEngineRuntime,
    req: IpcRequest,
    stop_flag: &AtomicBool,
) -> IpcResponse {
    match req {
        IpcRequest::Status => IpcResponse::Status(runtime.status()),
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
            let _ = reload_from_disk(config_path, runtime);
            IpcResponse::Ok
        }
        IpcRequest::SnapshotApply { .. } | IpcRequest::ReloadConfig => {
            match reload_from_disk(config_path, runtime) {
                Ok(()) => IpcResponse::Ok,
                Err(err) => IpcResponse::Error {
                    code: "reload_failed".to_string(),
                    message: err.to_string(),
                },
            }
        }
        IpcRequest::MonitorSet { device } => {
            if let Err(err) = runtime.send_command(EngineCommand::SetMonitorDevice(device)) {
                return engine_err_response(err);
            }
            let _ = reload_from_disk(config_path, runtime);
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
            let _ = reload_from_disk(config_path, runtime);
            IpcResponse::Ok
        }
        IpcRequest::Shutdown => {
            stop_flag.store(true, Ordering::SeqCst);
            IpcResponse::Ok
        }
        IpcRequest::GetConfig => IpcResponse::Config(runtime.config().clone()),
        IpcRequest::SendCommand(cmd) => match runtime.send_command(cmd) {
            Ok(()) => IpcResponse::Ok,
            Err(err) => engine_err_response(err),
        },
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
fn reload_from_disk(path: &Path, runtime: &mut AudioEngineRuntime) -> CliResult<()> {
    let text = fs::read_to_string(path)?;
    runtime.reload_config_str(&text)?;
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
        Ok(IpcResponse::Ok) | Ok(IpcResponse::Status(_)) | Ok(IpcResponse::Config(_)) => Ok(()),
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

/// Runs the headless audio engine daemon (`voxid run [--foreground]`).
#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
pub fn run_daemon(_path: &Path, _foreground: bool) -> CliResult<()> {
    Err("headless daemon (`voxid run`) is not supported on this target".into())
}

/// Runs `voxid monitor <set|clear>`, persisting to `config.toml` and notifying the live engine.
pub fn run_monitor(path: &Path, command: MonitorCommand) -> CliResult<()> {
    let device = match command {
        MonitorCommand::Set { device } => Some(device),
        MonitorCommand::Clear => None,
    };
    let config = vfs::load_config(path)?.unwrap_or_default();
    let mut next = config;
    next.monitor_device = device.clone();
    vfs::save_config(path, &next)?;
    notify_live_engine(IpcRequest::MonitorSet { device })
}

/// Runs `voxid bus monitor --id <ID> <on|off>`, persisting to `config.toml` and notifying the live engine.
pub fn run_bus(path: &Path, command: BusCommand) -> CliResult<()> {
    match command {
        BusCommand::Monitor { id, state } => {
            let enabled = state.as_bool();
            let mut next = vfs::load_config(path)?.unwrap_or_default();
            let bus = next
                .outputs
                .iter_mut()
                .find(|o| o.id == id)
                .ok_or_else(|| edit::EditError::DeviceNotFound {
                    kind: Some(DeviceKind::Output),
                    id: id.clone(),
                })?;
            bus.monitor = enabled;
            vfs::save_config(path, &next)?;
            notify_live_engine(IpcRequest::BusMonitor { id, enabled })
        }
    }
}
