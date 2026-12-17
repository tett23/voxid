//! `voxid` command line interface (docs/adr/0001-crate-layout-cli-and-plaintext-config.md).

mod driver_cmd;
mod engine_cmd;
mod mixer_cmd;
mod perf_cmd;
mod profile_cmd;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use engine_cmd::{BusCommand, CliResult, MonitorCommand, ToggleState};
use mixer_cmd::{
    DuckingCommand, GroupCommand, SendCommand, SnapshotCommand, SoloArg, modify_and_sync,
    reject_output_kind,
};
use voxid::config::{InputSourceKind, RecordingTarget, VoxidConfig};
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
    #[command(about = "Manage channel groups")]
    Group {
        #[command(subcommand)]
        command: GroupCommand,
    },
    #[command(about = "Manage sends from inputs to output buses")]
    Send {
        #[command(subcommand)]
        command: SendCommand,
    },
    #[command(about = "Manage output bus routing and monitoring")]
    Bus {
        #[command(subcommand)]
        command: BusCommand,
    },
    #[command(about = "Manage and apply mixer snapshots")]
    Snapshot {
        #[command(subcommand)]
        command: SnapshotCommand,
    },
    #[command(about = "Manage voice conversion profiles (profiles/<id>.toml)")]
    Profile {
        #[command(subcommand)]
        command: profile_cmd::ProfileCommand,
    },
    #[command(about = "Manage physical monitor output device")]
    Monitor {
        #[command(subcommand)]
        command: MonitorCommand,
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
    #[command(about = "Inspect embedded profiler metrics, hotspots, and run offline benchmarks")]
    Perf {
        #[command(subcommand)]
        command: perf_cmd::PerfCommand,
    },
    #[command(about = "Manage audio recording and output directory")]
    Record {
        #[command(subcommand)]
        command: RecordCommand,
    },
    #[command(about = "Manage sidechain ducking rules")]
    Ducking {
        #[command(subcommand)]
        command: DuckingCommand,
    },
}

#[derive(Debug, Subcommand)]
enum RecordCommand {
    #[command(about = "Start recording to a WAV file in the configured output directory")]
    Start {
        #[arg(
            long,
            value_name = "monitor|input:<id>|bus:<id>",
            help = "Recording tap target (defaults to config.recording.target)"
        )]
        target: Option<String>,
    },
    #[command(about = "Stop the active recording and finalize the WAV header")]
    Stop,
    #[command(about = "Show, set, or reset the recording output directory")]
    Dir {
        #[arg(value_name = "PATH", help = "New recording output directory")]
        path: Option<String>,
        #[arg(
            long,
            conflicts_with = "path",
            help = "Reset to platform default directory"
        )]
        reset: bool,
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
        #[arg(long, value_enum, help = "Device or input source kind")]
        kind: AddKind,
        #[arg(long, help = "Stable device id")]
        id: String,
        #[arg(long, help = "Display name (defaults to the id)")]
        name: Option<String>,
        #[arg(
            long,
            value_name = "PATH",
            help = "Audio file path for loop_audio or one_shot_audio"
        )]
        file: Option<String>,
        #[arg(long, help = "Start loop playback automatically when loaded")]
        auto_play: bool,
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
    #[command(about = "Set input stereo pan (-1.0 to 1.0)")]
    Pan {
        #[command(flatten)]
        target: Target,
        #[arg(long, allow_negative_numbers = true, help = "Stereo pan (-1.0 to 1.0)")]
        value: f32,
    },
    #[command(about = "Mute a configured device")]
    Mute(Target),
    #[command(about = "Unmute a configured device")]
    Unmute(Target),
    #[command(about = "Set input solo monitor mode")]
    Solo {
        #[command(flatten)]
        target: Target,
        #[arg(value_enum, help = "Solo monitor mode")]
        mode: SoloArg,
    },
    #[command(about = "Toggle input phase inversion")]
    Phase {
        #[command(flatten)]
        target: Target,
        #[arg(value_enum, help = "Enable or disable phase inversion")]
        state: ToggleState,
    },
    #[command(about = "Set input delay compensation in milliseconds")]
    Delay {
        #[command(flatten)]
        target: Target,
        #[arg(
            long,
            allow_negative_numbers = true,
            help = "Delay compensation in ms (0.0 to 500.0)"
        )]
        ms: f32,
    },
    #[command(about = "Toggle input voice conversion bypass")]
    Bypass {
        #[command(flatten)]
        target: Target,
        #[arg(value_enum, help = "Enable or disable voice conversion bypass")]
        state: ToggleState,
    },
    #[command(about = "Trigger playback from the beginning of a file audio source")]
    Trigger {
        #[arg(long, help = "Input device id")]
        id: String,
    },
    #[command(about = "Stop playback of a file audio source")]
    Stop {
        #[arg(long, help = "Input device id")]
        id: String,
    },
    #[command(about = "Start or stop a loop audio source")]
    Play {
        #[arg(long, help = "Input device id")]
        id: String,
        #[arg(value_enum, help = "Enable or disable loop playback")]
        state: ToggleState,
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

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Kind {
    Input,
    Output,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum AddKind {
    Input,
    Output,
    Virtual,
    Physical,
    Application,
    #[value(name = "system_audio")]
    SystemAudio,
    #[value(name = "loop_audio")]
    LoopAudio,
    #[value(name = "one_shot_audio")]
    OneShotAudio,
}

impl Kind {
    const fn as_str(self) -> &'static str {
        match self {
            Kind::Input => "input",
            Kind::Output => "output",
        }
    }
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
        Command::Group { command } => mixer_cmd::run_group(path, command),
        Command::Send { command } => mixer_cmd::run_send(path, command),
        Command::Snapshot { command } => mixer_cmd::run_snapshot(path, command),
        Command::Profile { command } => profile_cmd::run_profile(path, command),
        Command::Monitor { command } => engine_cmd::run_monitor(path, command),
        Command::Bus { command } => engine_cmd::run_bus(path, command),
        Command::Run { foreground } => engine_cmd::run_daemon(path, foreground),
        Command::Perf { command } => perf_cmd::run_perf(command),
        Command::Record { command } => run_record(path, command),
        Command::Ducking { command } => mixer_cmd::run_ducking(path, command),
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
        DevicesCommand::Add {
            kind,
            id,
            name,
            file,
            auto_play,
        } => modify_and_sync(
            path,
            |config| {
                let name = name.as_deref().unwrap_or(&id);
                match kind {
                    AddKind::Input | AddKind::Virtual => {
                        Ok(edit::add_device(config, DeviceKind::Input, &id, name)?)
                    }
                    AddKind::Output => Ok(edit::add_device(config, DeviceKind::Output, &id, name)?),
                    AddKind::Physical => {
                        let mut next = edit::add_device(config, DeviceKind::Input, &id, name)?;
                        if let Some(d) = next.inputs.iter_mut().find(|d| d.id == id) {
                            d.source_kind = InputSourceKind::PhysicalDevice;
                        }
                        Ok(next)
                    }
                    AddKind::Application => {
                        let mut next = edit::add_device(config, DeviceKind::Input, &id, name)?;
                        if let Some(d) = next.inputs.iter_mut().find(|d| d.id == id) {
                            d.source_kind = InputSourceKind::Application;
                        }
                        Ok(next)
                    }
                    AddKind::SystemAudio => {
                        let mut next = edit::add_device(config, DeviceKind::Input, &id, name)?;
                        if let Some(d) = next.inputs.iter_mut().find(|d| d.id == id) {
                            d.source_kind = InputSourceKind::SystemAudio;
                        }
                        Ok(next)
                    }
                    AddKind::LoopAudio => Ok(edit::add_file_audio_input(
                        config,
                        &id,
                        name,
                        InputSourceKind::LoopAudio,
                        file.as_deref().unwrap_or(""),
                        auto_play,
                    )?),
                    AddKind::OneShotAudio => Ok(edit::add_file_audio_input(
                        config,
                        &id,
                        name,
                        InputSourceKind::OneShotAudio,
                        file.as_deref().unwrap_or(""),
                        auto_play,
                    )?),
                }
            },
            IpcRequest::ReloadConfig,
        ),
        DevicesCommand::Remove(target) => modify_and_sync(
            path,
            |config| {
                Ok(edit::remove_device(
                    config,
                    target.kind.map(Into::into),
                    &target.id,
                )?)
            },
            IpcRequest::ReloadConfig,
        ),
        DevicesCommand::Enable(target) => modify_and_sync(
            path,
            |config| {
                Ok(edit::set_enabled(
                    config,
                    target.kind.map(Into::into),
                    &target.id,
                    true,
                )?)
            },
            IpcRequest::ReloadConfig,
        ),
        DevicesCommand::Disable(target) => modify_and_sync(
            path,
            |config| {
                Ok(edit::set_enabled(
                    config,
                    target.kind.map(Into::into),
                    &target.id,
                    false,
                )?)
            },
            IpcRequest::ReloadConfig,
        ),
        DevicesCommand::Gain { target, db } => modify_and_sync(
            path,
            |config| {
                Ok(edit::set_gain(
                    config,
                    target.kind.map(Into::into),
                    &target.id,
                    db,
                )?)
            },
            IpcRequest::DevicesGain {
                id: target.id.clone(),
                db,
            },
        ),
        DevicesCommand::Pan { target, value } => {
            reject_output_kind(target.kind.map(Into::into), &target.id)?;
            modify_and_sync(
                path,
                |config| Ok(edit::set_input_pan(config, &target.id, value)?),
                IpcRequest::DevicesPan {
                    id: target.id.clone(),
                    pan: value,
                },
            )
        }
        DevicesCommand::Mute(target) => {
            let kind_str = target.kind.map(|k| k.as_str().to_string());
            modify_and_sync(
                path,
                |config| {
                    Ok(edit::set_mute(
                        config,
                        target.kind.map(Into::into),
                        &target.id,
                        true,
                    )?)
                },
                IpcRequest::DevicesMute {
                    id: target.id.clone(),
                    kind: kind_str,
                    muted: true,
                },
            )
        }
        DevicesCommand::Unmute(target) => {
            let kind_str = target.kind.map(|k| k.as_str().to_string());
            modify_and_sync(
                path,
                |config| {
                    Ok(edit::set_mute(
                        config,
                        target.kind.map(Into::into),
                        &target.id,
                        false,
                    )?)
                },
                IpcRequest::DevicesMute {
                    id: target.id.clone(),
                    kind: kind_str,
                    muted: false,
                },
            )
        }
        DevicesCommand::Solo { target, mode } => {
            reject_output_kind(target.kind.map(Into::into), &target.id)?;
            let solo = mode.into();
            modify_and_sync(
                path,
                |config| Ok(edit::set_input_solo(config, &target.id, solo)?),
                IpcRequest::DevicesSolo {
                    id: target.id.clone(),
                    solo,
                },
            )
        }
        DevicesCommand::Phase { target, state } => {
            reject_output_kind(target.kind.map(Into::into), &target.id)?;
            let phase_invert = state.as_bool();
            modify_and_sync(
                path,
                |config| Ok(edit::set_input_phase(config, &target.id, phase_invert)?),
                IpcRequest::DevicesPhase {
                    id: target.id.clone(),
                    phase_invert,
                },
            )
        }
        DevicesCommand::Delay { target, ms } => {
            reject_output_kind(target.kind.map(Into::into), &target.id)?;
            modify_and_sync(
                path,
                |config| Ok(edit::set_input_delay(config, &target.id, ms)?),
                IpcRequest::DevicesDelay {
                    id: target.id.clone(),
                    ms,
                },
            )
        }
        DevicesCommand::Bypass { target, state } => {
            reject_output_kind(target.kind.map(Into::into), &target.id)?;
            let bypass = state.as_bool();
            modify_and_sync(
                path,
                |config| Ok(edit::set_input_bypass(config, &target.id, bypass)?),
                IpcRequest::DevicesBypass {
                    id: target.id.clone(),
                    bypass,
                },
            )
        }
        DevicesCommand::Trigger { id } => {
            engine_cmd::send_live_command(IpcRequest::InputTrigger { id })
        }
        DevicesCommand::Stop { id } => engine_cmd::send_live_command(IpcRequest::InputStop { id }),
        DevicesCommand::Play { id, state } => {
            engine_cmd::send_live_command(IpcRequest::InputLoopPlay {
                id,
                playing: state.as_bool(),
            })
        }
    }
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
        format!(
            "recording_active: {}",
            live.is_some_and(|s| s.recording_active)
        ),
        format!(
            "recording_elapsed_ms: {}",
            live.map_or(0, |s| s.recording_elapsed_ms)
        ),
        format!(
            "recording_output_dir: {}",
            vfs::resolve_recording_dir(path, config.recording.output_dir.as_deref()).display()
        ),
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

fn parse_recording_target(raw: &str) -> CliResult<RecordingTarget> {
    if raw == "monitor" {
        Ok(RecordingTarget::MonitorOutput)
    } else if let Some(id) = raw.strip_prefix("input:") {
        if id.is_empty() {
            return Err("recording target `input:` requires an input id".into());
        }
        Ok(RecordingTarget::Input { id: id.to_string() })
    } else if let Some(id) = raw.strip_prefix("bus:") {
        if id.is_empty() {
            return Err("recording target `bus:` requires an output bus id".into());
        }
        Ok(RecordingTarget::OutputBus { id: id.to_string() })
    } else {
        Err(format!(
            "invalid recording target `{raw}` (expected `monitor`, `input:<id>`, or `bus:<id>`)"
        )
        .into())
    }
}

fn run_record(path: &Path, command: RecordCommand) -> CliResult<()> {
    match command {
        RecordCommand::Start { target } => {
            let parsed = target.as_deref().map(parse_recording_target).transpose()?;
            engine_cmd::send_live_command(IpcRequest::StartRecording { target: parsed })
        }
        RecordCommand::Stop => engine_cmd::send_live_command(IpcRequest::StopRecording),
        RecordCommand::Dir {
            path: dir_arg,
            reset,
        } => {
            if reset {
                let (mut config, _) = load_or_default(path)?;
                config.recording.output_dir = None;
                vfs::save_config(path, &config)?;
                engine_cmd::notify_live_engine(IpcRequest::SetRecordingOutputDir {
                    output_dir: None,
                })?;
                println!("{}", vfs::resolve_recording_dir(path, None).display());
                Ok(())
            } else if let Some(dir) = dir_arg {
                let (mut config, _) = load_or_default(path)?;
                config.recording.output_dir = Some(dir.clone());
                vfs::save_config(path, &config)?;
                engine_cmd::notify_live_engine(IpcRequest::SetRecordingOutputDir {
                    output_dir: Some(dir.clone()),
                })?;
                println!("{}", vfs::resolve_recording_dir(path, Some(&dir)).display());
                Ok(())
            } else {
                let (config, _) = load_or_default(path)?;
                let effective =
                    vfs::resolve_recording_dir(path, config.recording.output_dir.as_deref());
                println!("{}", effective.display());
                Ok(())
            }
        }
    }
}
