//! `voxid` command line interface (docs/adr/0001-crate-layout-cli-and-plaintext-config.md).

mod driver_cmd;
mod engine_cmd;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use engine_cmd::{BusCommand, CliResult, MonitorCommand};
use voxid::config::VoxidConfig;
use voxid::edit::{self, DeviceKind};
use voxid::engine::IpcRequest;
use voxid::fs as vfs;
use voxid::ui_state::AudioEngineStatus;

/// Config file used when neither `--config` nor `VOXID_CONFIG` is given.
const DEFAULT_CONFIG: &str = "config.toml";

#[derive(Debug, Parser)]
#[command(
    name = "voxid",
    version,
    about = "Virtual audio device and mixer CLI for voxid"
)]
struct Cli {
    #[arg(
        short,
        long,
        value_name = "PATH",
        env = "VOXID_CONFIG",
        help = "Path to config.toml"
    )]
    config: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    #[command(about = "Show current configuration and device status")]
    Status,
    #[command(about = "Manage input and output devices")]
    Devices {
        #[command(subcommand)]
        command: DevicesCommand,
    },
    #[command(about = "Manage and apply mixer snapshots")]
    Snapshot {
        #[command(subcommand)]
        command: SnapshotCommand,
    },
    #[command(about = "Manage physical monitor output device")]
    Monitor {
        #[command(subcommand)]
        command: MonitorCommand,
    },
    #[command(about = "Manage output bus routing and monitoring")]
    Bus {
        #[command(subcommand)]
        command: BusCommand,
    },
    #[command(about = "Run the headless audio routing daemon")]
    Run {
        #[arg(
            long,
            help = "Keep the audio engine attached to the foreground terminal"
        )]
        foreground: bool,
    },
    #[command(about = "Install, update, and remove the native virtual audio driver")]
    Driver {
        #[command(subcommand)]
        command: driver_cmd::DriverCommand,
    },
    #[command(about = "Manage the systemd user unit for `voxid run` (Linux)")]
    Service {
        #[command(subcommand)]
        command: driver_cmd::ServiceCommand,
    },
}

#[derive(Debug, Subcommand)]
enum DevicesCommand {
    #[command(about = "List configured input and output devices")]
    List {
        #[arg(long, value_enum, help = "Show only devices of this kind")]
        kind: Option<Kind>,
    },
    #[command(about = "Add an input or output device")]
    Add {
        #[arg(long, value_enum, help = "Device kind")]
        kind: Kind,
        #[arg(long, help = "Stable device id")]
        id: String,
        #[arg(long, help = "Display name (defaults to the id)")]
        name: Option<String>,
    },
    #[command(about = "Remove a configured device")]
    Remove(Target),
    #[command(about = "Enable a configured device")]
    Enable(Target),
    #[command(about = "Disable a configured device")]
    Disable(Target),
    #[command(about = "Set device volume gain in dB")]
    Gain {
        #[command(flatten)]
        target: Target,
        #[arg(long, allow_negative_numbers = true, help = "Gain in dB")]
        db: f32,
    },
}

#[derive(Debug, Args)]
struct Target {
    #[arg(long, help = "Device id")]
    id: String,
    #[arg(
        long,
        value_enum,
        help = "Device kind, required when an input and an output share the id"
    )]
    kind: Option<Kind>,
}

#[derive(Debug, Subcommand)]
enum SnapshotCommand {
    #[command(about = "Apply a saved snapshot to the current configuration")]
    Apply {
        #[arg(help = "Snapshot id (reads snapshots/<ID>.toml next to config.toml)")]
        id: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Kind {
    Input,
    Output,
}

impl From<Kind> for DeviceKind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Input => DeviceKind::Input,
            Kind::Output => DeviceKind::Output,
        }
    }
}

type CliResultAlias<T> = CliResult<T>;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let path = cli
        .config
        .clone()
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CONFIG));
    match cli.command {
        Command::Driver { command } => driver_cmd::run_driver(command),
        Command::Service { command } => driver_cmd::run_service(&path, command),
        other => match run_command(&path, other) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("voxid: error: {error}");
                ExitCode::FAILURE
            }
        },
    }
}

fn run_command(path: &Path, command: Command) -> CliResultAlias<()> {
    match command {
        Command::Status => {
            let (config, exists) = load_or_default(path)?;
            let live = engine_cmd::query_live_status();
            print!("{}", render_status(path, &config, exists, live.as_ref()));
            Ok(())
        }
        Command::Devices { command } => run_devices(path, command),
        Command::Snapshot {
            command: SnapshotCommand::Apply { id },
        } => {
            modify(path, |config| {
                let snapshot = vfs::load_snapshot(path, &id)?;
                Ok(edit::apply_snapshot(config, &snapshot)?)
            })?;
            engine_cmd::notify_live_engine(IpcRequest::SnapshotApply { id })
        }
        Command::Monitor { command } => engine_cmd::run_monitor(path, command),
        Command::Bus { command } => engine_cmd::run_bus(path, command),
        Command::Run { foreground } => engine_cmd::run_daemon(path, foreground),
        Command::Driver { .. } | Command::Service { .. } => unreachable!(),
    }
}

fn run_devices(path: &Path, command: DevicesCommand) -> CliResult<()> {
    match command {
        DevicesCommand::List { kind } => {
            let (config, _) = load_or_default(path)?;
            print!("{}", render_devices(&config, kind.map(DeviceKind::from)));
            Ok(())
        }
        DevicesCommand::Add { kind, id, name } => {
            modify(path, |config| {
                let name = name.as_deref().unwrap_or(&id);
                Ok(edit::add_device(config, kind.into(), &id, name)?)
            })?;
            engine_cmd::notify_live_engine(IpcRequest::ReloadConfig)
        }
        DevicesCommand::Remove(target) => {
            modify(path, |config| {
                Ok(edit::remove_device(
                    config,
                    target.kind.map(Into::into),
                    &target.id,
                )?)
            })?;
            engine_cmd::notify_live_engine(IpcRequest::ReloadConfig)
        }
        DevicesCommand::Enable(target) => {
            modify(path, |config| {
                Ok(edit::set_enabled(
                    config,
                    target.kind.map(Into::into),
                    &target.id,
                    true,
                )?)
            })?;
            engine_cmd::notify_live_engine(IpcRequest::ReloadConfig)
        }
        DevicesCommand::Disable(target) => {
            modify(path, |config| {
                Ok(edit::set_enabled(
                    config,
                    target.kind.map(Into::into),
                    &target.id,
                    false,
                )?)
            })?;
            engine_cmd::notify_live_engine(IpcRequest::ReloadConfig)
        }
        DevicesCommand::Gain { target, db } => {
            modify(path, |config| {
                Ok(edit::set_gain(
                    config,
                    target.kind.map(Into::into),
                    &target.id,
                    db,
                )?)
            })?;
            engine_cmd::notify_live_engine(IpcRequest::DevicesGain { id: target.id, db })
        }
    }
}

/// Loads the config (or the default when the file is missing), applies `f`,
/// and writes the result atomically only when `f` succeeds.
fn modify(path: &Path, f: impl FnOnce(&VoxidConfig) -> CliResult<VoxidConfig>) -> CliResult<()> {
    let (config, _) = load_or_default(path)?;
    let next = f(&config)?;
    vfs::save_config(path, &next)?;
    Ok(())
}

fn load_or_default(path: &Path) -> CliResult<(VoxidConfig, bool)> {
    Ok(match vfs::load_config(path)? {
        Some(config) => (config, true),
        None => (VoxidConfig::default(), false),
    })
}

fn render_status(
    path: &Path,
    config: &VoxidConfig,
    exists: bool,
    live: Option<&AudioEngineStatus>,
) -> String {
    let count_enabled = |flags: Vec<bool>| flags.iter().filter(|e| **e).count();
    let header = [
        format!(
            "config: {}{}",
            path.display(),
            if exists { "" } else { " (not created yet)" }
        ),
        format!("running: {}", live.is_some_and(|s| s.running)),
        format!("schema_version: {}", config.schema_version),
        format!("sample_rate: {} Hz", config.audio.sample_rate),
        format!("buffer_frames: {}", config.audio.buffer_frames),
        format!(
            "active_snapshot: {}",
            config.active_snapshot.as_deref().unwrap_or("(none)")
        ),
        format!(
            "active_profile: {}",
            config.active_profile.as_deref().unwrap_or("(none)")
        ),
        format!(
            "inputs: {} ({} enabled)",
            config.inputs.len(),
            count_enabled(config.inputs.iter().map(|d| d.enabled).collect())
        ),
        format!(
            "outputs: {} ({} enabled)",
            config.outputs.len(),
            count_enabled(config.outputs.iter().map(|d| d.enabled).collect())
        ),
        format!("groups: {}", config.groups.len()),
        format!("sends: {}", config.sends.len()),
    ]
    .map(|line| line + "\n")
    .concat();
    header + &render_devices(config, None)
}

fn render_devices(config: &VoxidConfig, kind: Option<DeviceKind>) -> String {
    let config = config.normalized();
    let row = |kind: DeviceKind, id: &str, enabled: bool, gain: f32, name: &str| {
        format!(
            "{kind}\t{id}\t{}\t{gain:+.1} dB\t{name}\n",
            if enabled { "enabled" } else { "disabled" }
        )
    };
    let inputs = config
        .inputs
        .iter()
        .filter(|_| kind != Some(DeviceKind::Output))
        .map(|d| row(DeviceKind::Input, &d.id, d.enabled, d.gain_db, &d.name));
    let outputs = config
        .outputs
        .iter()
        .filter(|_| kind != Some(DeviceKind::Input))
        .map(|d| row(DeviceKind::Output, &d.id, d.enabled, d.gain_db, &d.name));
    inputs.chain(outputs).collect()
}
