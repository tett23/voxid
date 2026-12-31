//! `voxid run` entry point (wiring for [`voxid::host`]), live-engine IPC
//! client helpers, and the `monitor` and `bus` subcommands of the `voxid` CLI
//! (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

use std::path::Path;
#[cfg(any(all(unix, not(target_arch = "wasm32")), target_os = "windows"))]
use std::sync::Arc;
#[cfg(any(all(unix, not(target_arch = "wasm32")), target_os = "windows"))]
use std::sync::atomic::{AtomicBool, Ordering};

use clap::{Subcommand, ValueEnum};
use voxid::edit::{self, DeviceKind};
#[cfg(all(unix, not(target_arch = "wasm32")))]
use voxid::engine::{
    EngineError, IpcResponse, default_runtime_dir, engine_endpoint, send_ipc_request,
};
use voxid::engine::{IoDiagnosticsSnapshot, IpcRequest};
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

/// Runs the headless audio engine daemon (`voxid run [--foreground]`) through
/// the core engine host ([`voxid::host::run_headless_daemon`]), wiring the
/// Ctrl-C handler and, on Linux, the PipeWire virtual backend.
#[cfg(any(all(unix, not(target_arch = "wasm32")), target_os = "windows"))]
pub fn run_daemon(
    path: &Path,
    _foreground: bool,
    allow_missing_config: bool,
    wait_for_lock: bool,
) -> CliResult<()> {
    let hooks = voxid::host::HeadlessDaemonHooks {
        install_stop_handler: Box::new(|stop_flag: Arc<AtomicBool>| {
            ctrlc::set_handler(move || {
                stop_flag.store(true, Ordering::SeqCst);
            })?;
            Ok(())
        }),
        #[cfg(target_os = "linux")]
        open_virtual_backend: Box::new(|| {
            let (backend, warning) = voxid_pipewire::linux::PipeWireBackend::open_default();
            let ring_arena = backend.virtual_ring_arena();
            voxid::host::LinuxVirtualBackend {
                backend: Box::new(backend),
                ring_arena,
                warning,
            }
        }),
    };
    let options = voxid::host::DaemonRunOptions {
        allow_missing_config,
        wait_for_lock,
        ..voxid::host::DaemonRunOptions::from_env()
    };
    voxid::host::run_headless_daemon_with(path, options, hooks)
}

/// Queries the running engine over IPC if available.
#[cfg(all(unix, not(target_arch = "wasm32")))]
#[must_use]
pub fn query_live_status() -> Option<AudioEngineStatus> {
    let sock = engine_endpoint(&default_runtime_dir());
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

/// Asks the running engine about its audio devices, if available (root ADR 0289).
#[cfg(all(unix, not(target_arch = "wasm32")))]
#[must_use]
pub fn query_live_io_diagnostics() -> Option<IoDiagnosticsSnapshot> {
    let sock = engine_endpoint(&default_runtime_dir());
    match send_ipc_request(&sock, &IpcRequest::IoDiagnostics) {
        Ok(IpcResponse::IoDiagnostics(diagnostics)) => Some(diagnostics),
        _ => None,
    }
}

/// Asks the running engine about its audio devices, if available (root ADR 0289).
#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
#[must_use]
pub fn query_live_io_diagnostics() -> Option<IoDiagnosticsSnapshot> {
    None
}

/// The answer of a live engine that refused a request.
#[derive(Debug)]
pub struct EngineRefusal {
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for EngineRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for EngineRefusal {}

/// Notifies a running engine (if any) after a config mutation.
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub fn notify_live_engine(request: IpcRequest) -> CliResult<()> {
    let sock = engine_endpoint(&default_runtime_dir());
    match send_ipc_request(&sock, &request) {
        Ok(IpcResponse::Ok)
        | Ok(IpcResponse::Hello { .. })
        | Ok(IpcResponse::StreamHello { .. })
        | Ok(IpcResponse::TelemetryBatch { .. })
        | Ok(IpcResponse::Status(_))
        | Ok(IpcResponse::Config(_))
        | Ok(IpcResponse::Ack(_))
        | Ok(IpcResponse::Catalog(_))
        | Ok(IpcResponse::SeQueueStatus(_))
        | Ok(IpcResponse::Playback(_))
        | Ok(IpcResponse::ProfilerReport(_))
        | Ok(IpcResponse::ProfilerTraceJson(_))
        | Ok(IpcResponse::IoDiagnostics(_))
        | Ok(IpcResponse::Preview(_))
        | Ok(IpcResponse::Player(_)) => Ok(()),
        Ok(IpcResponse::RevisionMismatch(mm)) => {
            Err(format!("config revision mismatch (current={})", mm.current_revision).into())
        }
        Ok(IpcResponse::Error { code, message }) => Err(EngineRefusal { code, message }.into()),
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
    let sock = engine_endpoint(&default_runtime_dir());
    match send_ipc_request(&sock, &request) {
        Ok(IpcResponse::Ok)
        | Ok(IpcResponse::Hello { .. })
        | Ok(IpcResponse::StreamHello { .. })
        | Ok(IpcResponse::TelemetryBatch { .. })
        | Ok(IpcResponse::Status(_))
        | Ok(IpcResponse::Config(_))
        | Ok(IpcResponse::Ack(_))
        | Ok(IpcResponse::Catalog(_))
        | Ok(IpcResponse::SeQueueStatus(_))
        | Ok(IpcResponse::Playback(_))
        | Ok(IpcResponse::ProfilerReport(_))
        | Ok(IpcResponse::ProfilerTraceJson(_))
        | Ok(IpcResponse::IoDiagnostics(_))
        | Ok(IpcResponse::Preview(_))
        | Ok(IpcResponse::Player(_)) => Ok(()),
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

/// Runs the headless audio engine daemon (`voxid run [--foreground]`).
#[cfg(not(any(all(unix, not(target_arch = "wasm32")), target_os = "windows")))]
pub fn run_daemon(
    _path: &Path,
    _foreground: bool,
    _allow_missing_config: bool,
    _wait_for_lock: bool,
) -> CliResult<()> {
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
