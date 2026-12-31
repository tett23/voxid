//! `voxid` command line interface (docs/adr/0001-crate-layout-cli-and-plaintext-config.md).

mod chain_cmd;
mod config_profile_cmd;
mod daemon_cmd;
mod driver_cmd;
mod engine_cmd;
mod help_cmd;
mod install_cmd;
mod mixer_cmd;
mod obs_cmd;
mod perf_cmd;
#[cfg(any(unix, windows))]
mod player_cmd;
mod profile_cmd;
mod record_repair_cmd;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use engine_cmd::{BusCommand, CliResult, MonitorCommand, ToggleState};
use mixer_cmd::{
    DuckingCommand, GroupCommand, SendCommand, SnapshotCommand, SoloArg, lock_config,
    modify_and_sync, reject_output_kind,
};
use voxid::config::{
    BgmDeckConfig, BgmTransitionMode, InputSourceKind, RecordingTarget, VoxidConfig,
};
use voxid::edit::{self, DeviceKind, TrackDeck};
use voxid::engine::{IoDiagnosticsSnapshot, IpcRequest, IpcResponse, RECORDING_CLOSED_TEXT};
use voxid::fs as vfs;
use voxid::telemetry::AudioEngineStatus;

/// Deprecated fallback constant; actual default resolution uses `vfs::resolve_default_config_path` (root ADR 0202).
#[allow(dead_code)]
const DEFAULT_CONFIG: &str = "config.toml";

#[derive(Debug, Parser)]
#[command(
    name = "voxid",
    version,
    about = "Virtual audio device and mixer CLI for voxid",
    disable_help_subcommand = true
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
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Not offered yet: nothing sends its requests to the player (root ADR 0262).
    #[cfg(any(unix, windows))]
    #[command(hide = true, about = "Run the player of audio files")]
    Player {
        #[command(subcommand)]
        command: player_cmd::PlayerCommand,
    },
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
    #[command(
        name = "config-profile",
        about = "Manage reusable audio configuration profiles (config-profiles/<id>.toml)"
    )]
    ConfigProfile {
        #[command(subcommand)]
        command: config_profile_cmd::ConfigProfileCommand,
    },
    #[command(
        about = "Export and import hardware-independent portable DSP chain presets (*.voxid-chain.toml)"
    )]
    Chain {
        #[command(subcommand)]
        command: chain_cmd::ChainCommand,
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
        #[arg(
            long,
            help = "Start with the default configuration in memory when config.toml is missing (the file is not created)"
        )]
        allow_missing_config: bool,
        #[arg(
            long,
            help = "Wait until no other audio engine is running instead of failing (used by the OS service)"
        )]
        wait_for_lock: bool,
    },
    #[command(about = "Install, update, and remove the native virtual audio driver")]
    Driver {
        #[command(subcommand)]
        command: driver_cmd::DriverCommand,
    },
    #[command(about = "Inspect and verify Voxid installation and virtual audio I/O readiness")]
    Install {
        #[command(subcommand)]
        command: install_cmd::InstallCommand,
    },
    #[command(
        about = "Uninstall Voxid, its virtual audio driver, and user-level daemon registration"
    )]
    Uninstall(install_cmd::UninstallArgs),
    #[command(
        about = "Manage the unprivileged user-level voxid audio daemon service",
        long_about = "Manage the unprivileged user-level voxid audio daemon service\n\nInstalls, removes, starts, stops, and inspects the resident audio engine\ndaemon for the current user (LaunchAgent on macOS, systemd --user on Linux,\nor user-level Task Scheduler on Windows). Never requires root and refuses to\nrun install/start as root on Unix."
    )]
    Daemon {
        #[command(subcommand)]
        command: daemon_cmd::DaemonCommand,
    },
    #[command(about = "Low-level audio engine runtime commands")]
    Engine {
        #[command(subcommand)]
        command: daemon_cmd::EngineCommand,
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
    #[command(about = "Control the BGM deck playback and fade transitions")]
    Bgm {
        #[command(subcommand)]
        command: BgmCommand,
    },
    #[command(about = "Manage foley loop tracks played through the Foley Loops input")]
    Foley {
        #[command(subcommand)]
        command: FoleyCommand,
    },
    #[command(about = "Trigger and inspect independent FIFO SE queues")]
    Se {
        #[command(subcommand)]
        command: SeCommand,
    },
    #[command(about = "Manage OBS WebSocket v5 scene-triggered preset switching")]
    Obs {
        #[command(subcommand)]
        command: obs_cmd::ObsCommand,
    },
    #[command(about = "Show human-readable or AI-structured help for voxid commands")]
    Help(help_cmd::HelpArgs),
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BgmModeArg {
    Instant,
    Fade,
}

impl From<BgmModeArg> for BgmTransitionMode {
    fn from(arg: BgmModeArg) -> Self {
        match arg {
            BgmModeArg::Instant => Self::Instant,
            BgmModeArg::Fade => Self::Fade,
        }
    }
}

#[derive(Debug, Subcommand)]
enum BgmCommand {
    #[command(about = "Start or resume BGM playback")]
    Play {
        #[arg(long, value_name = "ID", help = "BGM track id")]
        track: Option<String>,
        #[arg(long, value_enum, help = "Transition mode")]
        mode: Option<BgmModeArg>,
        #[arg(
            long,
            value_name = "SEC",
            help = "Fade duration in seconds (0.1..=10.0)"
        )]
        fade_seconds: Option<f32>,
    },
    #[command(about = "Stop BGM playback (instant or fade out)")]
    Stop {
        #[arg(long, value_enum, help = "Transition mode")]
        mode: Option<BgmModeArg>,
        #[arg(
            long,
            value_name = "SEC",
            help = "Fade duration in seconds (0.1..=10.0)"
        )]
        fade_seconds: Option<f32>,
    },
    #[command(about = "Switch active BGM track with instant or fade transition")]
    Switch {
        #[arg(value_name = "TRACK_ID", help = "Target BGM track id")]
        track_id: String,
        #[arg(long, value_enum, help = "Transition mode")]
        mode: Option<BgmModeArg>,
        #[arg(
            long,
            value_name = "SEC",
            help = "Fade duration in seconds (0.1..=10.0)"
        )]
        fade_seconds: Option<f32>,
    },
    #[command(about = "Set default fade duration in seconds (0.1..=10.0)")]
    Fade {
        #[arg(value_name = "SECONDS", help = "Fade duration in seconds")]
        seconds: f32,
    },
    #[command(
        about = "Add an audio file as a BGM deck track (creates the BGM Deck input if missing)"
    )]
    AddTrack(AddTrackArgs),
    #[command(about = "Remove a BGM deck track by id")]
    RemoveTrack {
        #[arg(value_name = "TRACK_ID", help = "BGM track id")]
        track_id: String,
    },
}

#[derive(Debug, Args)]
struct AddTrackArgs {
    #[arg(long, value_name = "PATH", help = "Audio file to add")]
    file: PathBuf,
    #[arg(long, value_name = "NAME", help = "Track name (default: file stem)")]
    name: Option<String>,
}

#[derive(Debug, Subcommand)]
enum FoleyCommand {
    #[command(
        about = "Add an audio file as a foley loop track (creates the Foley Loops input if missing)"
    )]
    Add(AddTrackArgs),
    #[command(about = "Remove a foley loop track by id")]
    Remove {
        #[arg(value_name = "TRACK_ID", help = "Foley loop track id")]
        track_id: String,
    },
    #[command(about = "Start or stop a foley loop track")]
    Play {
        #[arg(value_name = "TRACK_ID", help = "Foley loop track id")]
        track_id: String,
        #[arg(value_enum, help = "Start or stop the loop")]
        state: ToggleState,
    },
}

#[derive(Debug, Subcommand)]
enum SeCommand {
    #[command(about = "Enqueue an SE clip onto a target queue")]
    Trigger {
        #[arg(value_name = "QUEUE_ID", help = "Target SE queue id")]
        queue_id: String,
        #[arg(value_name = "BUTTON_OR_ASSET_ID", help = "SE button id or asset path")]
        button_or_asset_id: String,
    },
    #[command(about = "Clear queued SE items in a queue")]
    Clear {
        #[arg(value_name = "QUEUE_ID", help = "Target SE queue id")]
        queue_id: String,
    },
    #[command(about = "Show active and queued SE counts per queue")]
    Status {
        #[arg(long, value_name = "QUEUE_ID", help = "Filter by SE queue id")]
        queue: Option<String>,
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
    #[command(about = "Recover the length of recordings left unfinished by a crash")]
    Repair {
        #[arg(
            required = true,
            value_name = "FILE",
            help = "Recording WAV files to check"
        )]
        files: Vec<PathBuf>,
        #[arg(long, help = "Update the WAV header in place (default: only report)")]
        write: bool,
    },
}

#[derive(Debug, Subcommand)]
enum DevicesCommand {
    #[command(about = "List configured input and output devices")]
    List {
        #[arg(long, value_enum, help = "Show only devices of this kind")]
        kind: Option<Kind>,
    },
    #[command(about = "Discover OS physical audio devices and virtual backend status")]
    Discover {
        #[arg(long, help = "Emit discovered devices as JSON")]
        json: bool,
    },
    #[command(about = "Add an input or output device")]
    Add {
        #[arg(long, value_enum, help = "Device or input source kind")]
        kind: AddKind,
        #[arg(long, help = "Stable device id")]
        id: String,
        #[arg(long, help = "Display name (defaults to the id)")]
        name: Option<String>,
    },
    #[command(about = "Remove a configured device")]
    Remove(Target),
    #[command(about = "Rename a configured device")]
    Rename {
        #[command(flatten)]
        target: Target,
        #[arg(long, help = "New display name")]
        name: String,
    },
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
    #[value(name = "bgm_deck")]
    BgmDeck,
    #[value(name = "foley_loops")]
    FoleyLoops,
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
    let path = vfs::resolve_default_config_path(cli.config.as_deref(), None);
    match cli.command {
        None => help_cmd::run_root_human_help(&mut Cli::command()),
        Some(Command::Help(args)) => help_cmd::run_help(&mut Cli::command(), args),
        Some(Command::Daemon { command }) => daemon_cmd::run_daemon_cli(&path, command),
        #[cfg(any(unix, windows))]
        Some(Command::Player { command }) => player_cmd::run(&path, &command),
        Some(Command::Driver { command }) => driver_cmd::run_driver(command),
        Some(Command::Install { command }) => install_cmd::run_install(&path, command),
        Some(Command::Uninstall(args)) => install_cmd::run_uninstall(&path, args),
        Some(Command::Service { command }) => driver_cmd::run_service(&path, command),
        Some(other) => match run_command(&path, other) {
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
        Command::Help(_) => unreachable!("help command is handled before config loading"),
        Command::Status => {
            let (config, exists) = load_or_default(path)?;
            let live = engine_cmd::query_live_status();
            print!("{}", render_status(path, &config, exists, live.as_ref()));
            if let Some(diagnostics) = live.and_then(|_| engine_cmd::query_live_io_diagnostics()) {
                println!("{}", render_audio_state(&diagnostics));
            }
            Ok(())
        }
        Command::Devices { command } => run_devices(path, command),
        Command::Group { command } => mixer_cmd::run_group(path, command),
        Command::Send { command } => mixer_cmd::run_send(path, command),
        Command::Snapshot { command } => mixer_cmd::run_snapshot(path, command),
        Command::Profile { command } => profile_cmd::run_profile(path, command),
        Command::ConfigProfile { command } => config_profile_cmd::run_config_profile(path, command),
        Command::Chain { command } => chain_cmd::run_chain(path, command),
        Command::Monitor { command } => engine_cmd::run_monitor(path, command),
        Command::Bus { command } => engine_cmd::run_bus(path, command),
        Command::Run {
            foreground,
            allow_missing_config,
            wait_for_lock,
        } => engine_cmd::run_daemon(path, foreground, allow_missing_config, wait_for_lock),
        Command::Engine {
            command:
                daemon_cmd::EngineCommand::Serve {
                    foreground,
                    allow_missing_config,
                },
        } => engine_cmd::run_daemon(path, foreground, allow_missing_config, false),
        Command::Daemon { .. } => unreachable!("daemon command is handled with ExitCode"),
        Command::Perf { command } => perf_cmd::run_perf(command),
        #[cfg(any(unix, windows))]
        Command::Player { .. } => unreachable!("player command is handled with ExitCode"),
        Command::Record { command } => run_record(path, command),
        Command::Ducking { command } => mixer_cmd::run_ducking(path, command),
        Command::Bgm { command } => run_bgm(path, command),
        Command::Foley { command } => run_foley(path, command),
        Command::Se { command } => run_se(path, command),
        Command::Obs { command } => obs_cmd::run_obs(path, command),
        Command::Driver { .. }
        | Command::Install { .. }
        | Command::Uninstall(_)
        | Command::Service { .. } => unreachable!(),
    }
}

fn run_bgm(path: &Path, command: BgmCommand) -> CliResult<()> {
    match command {
        BgmCommand::Play {
            track,
            mode,
            fade_seconds,
        } => {
            let req = IpcRequest::BgmPlay {
                track_id: track.clone(),
                mode: mode.map(Into::into),
                fade_seconds,
            };
            modify_and_sync(
                path,
                |config| {
                    require_bgm_deck(config)?;
                    if let Some(ref t) = track {
                        require_bgm_track(config, t)?;
                    }
                    let mut next = config.clone();
                    if let Some(ref t) = track {
                        next.bgm_deck.active_track_id = Some(t.clone());
                    }
                    if let Some(m) = mode {
                        next.bgm_deck.transition_mode = m.into();
                    }
                    if let Some(sec) = fade_seconds {
                        next.bgm_deck.fade_seconds = BgmDeckConfig::clamp_fade_seconds(sec);
                    }
                    Ok(next)
                },
                req,
            )
        }
        BgmCommand::Stop { mode, fade_seconds } => {
            let req = IpcRequest::BgmStop {
                mode: mode.map(Into::into),
                fade_seconds,
            };
            send_live_ipc_or_ok(req)
        }
        BgmCommand::Switch {
            track_id,
            mode,
            fade_seconds,
        } => {
            let req = IpcRequest::BgmSwitch {
                track_id: track_id.clone(),
                mode: mode.map(Into::into),
                fade_seconds,
            };
            modify_and_sync(
                path,
                |config| {
                    require_bgm_deck(config)?;
                    require_bgm_track(config, &track_id)?;
                    let mut next = config.clone();
                    next.bgm_deck.active_track_id = Some(track_id.clone());
                    if let Some(m) = mode {
                        next.bgm_deck.transition_mode = m.into();
                    }
                    if let Some(sec) = fade_seconds {
                        next.bgm_deck.fade_seconds = BgmDeckConfig::clamp_fade_seconds(sec);
                    }
                    Ok(next)
                },
                req,
            )
        }
        BgmCommand::Fade { seconds } => {
            if !seconds.is_finite() {
                return Err(format!("fade seconds must be finite, got {seconds}").into());
            }
            let clamped = BgmDeckConfig::clamp_fade_seconds(seconds);
            modify_and_sync(
                path,
                |config| {
                    require_bgm_deck(config)?;
                    let mut next = config.clone();
                    next.bgm_deck.fade_seconds = clamped;
                    Ok(next)
                },
                IpcRequest::BgmSetFade {
                    fade_seconds: clamped,
                },
            )
        }
        BgmCommand::AddTrack(args) => add_track(path, TrackDeck::Bgm, &args),
        BgmCommand::RemoveTrack { track_id } => remove_track(path, TrackDeck::Bgm, &track_id),
    }
}

fn require_bgm_deck(config: &VoxidConfig) -> CliResult<()> {
    if config.has_enabled_bgm_deck_input() {
        Ok(())
    } else {
        Err("no enabled BGM Deck input configured".into())
    }
}

fn require_bgm_track(config: &VoxidConfig, track_id: &str) -> CliResult<()> {
    if config.bgm_deck.has_track(track_id) {
        Ok(())
    } else {
        Err(format!("no BGM track with id `{track_id}`").into())
    }
}

fn run_foley(path: &Path, command: FoleyCommand) -> CliResult<()> {
    match command {
        FoleyCommand::Add(args) => add_track(path, TrackDeck::Foley, &args),
        FoleyCommand::Remove { track_id } => remove_track(path, TrackDeck::Foley, &track_id),
        FoleyCommand::Play { track_id, state } => send_live_ipc_or_ok(IpcRequest::FoleyPlay {
            track_id,
            playing: state.as_bool(),
        }),
    }
}

/// Adds a track and prints its id, which the other track commands take.
fn add_track(path: &Path, deck: TrackDeck, args: &AddTrackArgs) -> CliResult<()> {
    // The engine runs in another process, so a path relative to this one would not resolve.
    let file = std::path::absolute(&args.file)?;
    let name = args.name.clone().unwrap_or_else(|| {
        file.file_stem()
            .unwrap_or(file.as_os_str())
            .to_string_lossy()
            .into_owned()
    });
    let file = file.display().to_string();
    let mut added = None;
    modify_and_sync(
        path,
        |config| {
            let (next, id) = edit::add_track(config, deck, &name, &file)?;
            added = Some(id);
            Ok(next)
        },
        IpcRequest::ReloadConfig,
    )?;
    if let Some(id) = added {
        println!("{id}");
    }
    Ok(())
}

fn remove_track(path: &Path, deck: TrackDeck, track_id: &str) -> CliResult<()> {
    modify_and_sync(
        path,
        |config| Ok(edit::remove_track(config, deck, track_id)?),
        IpcRequest::ReloadConfig,
    )
}

fn run_se(path: &Path, command: SeCommand) -> CliResult<()> {
    match command {
        SeCommand::Trigger {
            queue_id,
            button_or_asset_id,
        } => send_live_ipc_or_ok(IpcRequest::SeEnqueue {
            queue_id,
            button_or_asset_id,
        }),
        SeCommand::Clear { queue_id } => send_live_ipc_or_ok(IpcRequest::SeClearQueue { queue_id }),
        SeCommand::Status { queue } => {
            #[cfg(all(unix, not(target_arch = "wasm32")))]
            {
                let sock = voxid::engine::engine_endpoint(&voxid::engine::default_runtime_dir());
                match voxid::engine::send_ipc_request(
                    &sock,
                    &IpcRequest::SeQueueStatus {
                        queue_id: queue.clone(),
                    },
                ) {
                    Ok(IpcResponse::SeQueueStatus(entries)) => {
                        for entry in entries {
                            println!(
                                "{}\t{}\tactive={}\tqueued={}/{}\trejected={}",
                                entry.queue_id,
                                entry.name,
                                entry.active,
                                entry.queued,
                                entry.capacity,
                                entry.rejected
                            );
                        }
                        Ok(())
                    }
                    Ok(IpcResponse::Error { code, message }) => {
                        Err(format!("{code}: {message}").into())
                    }
                    Ok(other) => Err(format!("unexpected IPC response: {other:?}").into()),
                    Err(voxid::engine::EngineError::NotRunning) => {
                        let (config, _) = load_or_default(path)?;
                        for q in &config.se_queues {
                            if queue.as_deref().is_none_or(|id| id == q.id) {
                                println!(
                                    "{}\t{}\tactive=0\tqueued=0/{}\trejected=0 (offline)",
                                    q.id, q.name, q.max_queue_len
                                );
                            }
                        }
                        Ok(())
                    }
                    Err(err) => Err(err.into()),
                }
            }
            #[cfg(not(all(unix, not(target_arch = "wasm32"))))]
            {
                let (config, _) = load_or_default(path)?;
                for q in &config.se_queues {
                    if queue.as_deref().is_none_or(|id| id == q.id) {
                        println!(
                            "{}\t{}\tactive=0\tqueued=0/{}\trejected=0 (offline)",
                            q.id, q.name, q.max_queue_len
                        );
                    }
                }
                Ok(())
            }
        }
    }
}

#[cfg(all(unix, not(target_arch = "wasm32")))]
fn send_live_ipc_or_ok(req: IpcRequest) -> CliResult<()> {
    let sock = voxid::engine::engine_endpoint(&voxid::engine::default_runtime_dir());
    match voxid::engine::send_ipc_request(&sock, &req) {
        Ok(IpcResponse::Ok) => Ok(()),
        Ok(IpcResponse::Error { code, message }) => Err(format!("{code}: {message}").into()),
        Ok(other) => Err(format!("unexpected IPC response: {other:?}").into()),
        Err(err) => Err(err.into()),
    }
}

#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
fn send_live_ipc_or_ok(_req: IpcRequest) -> CliResult<()> {
    Err("live IPC is not supported on this target".into())
}

fn run_devices(path: &Path, command: DevicesCommand) -> CliResult<()> {
    match command {
        DevicesCommand::List { kind } => {
            let (config, _) = load_or_default(path)?;
            print!("{}", render_devices(&config, kind.map(DeviceKind::from)));
            Ok(())
        }
        DevicesCommand::Discover { json } => discover_devices(json),
        DevicesCommand::Add { kind, id, name } => modify_and_sync(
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
                    AddKind::BgmDeck => {
                        Ok(edit::add_deck_input(config, TrackDeck::Bgm, &id, name)?)
                    }
                    AddKind::FoleyLoops => {
                        Ok(edit::add_deck_input(config, TrackDeck::Foley, &id, name)?)
                    }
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
        DevicesCommand::Rename { target, name } => {
            let lock = lock_config(path)?;
            let (config, _) = load_or_default(path)?;
            let kind_opt = target.kind.map(Into::into);
            let next = edit::rename_device(&config, kind_opt, &target.id, &name)?;
            let resolved_kind = match kind_opt {
                Some(k) => k,
                None => {
                    if config.inputs.iter().any(|d| d.id == target.id) {
                        DeviceKind::Input
                    } else {
                        DeviceKind::Output
                    }
                }
            };
            lock.save_config(&next)?;
            drop(lock);
            if let Err(err) = engine_cmd::notify_live_engine(IpcRequest::ReloadConfig) {
                eprintln!("voxid: warning: failed to reload running engine: {err}");
            }
            println!(
                "Renamed {resolved_kind} device `{}` to \"{}\"",
                target.id,
                name.trim()
            );
            Ok(())
        }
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
    }
}

fn discover_devices(json: bool) -> CliResult<()> {
    use serde::Serialize;
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    use voxid::backend::AudioBackend;
    use voxid::backend::{DeviceDirection, VirtualDeviceSpec};
    use voxid::catalog::{AudioSourceCatalog, CatalogSnapshot, NativeAudioSourceCatalog};

    #[derive(Debug, Serialize)]
    struct VirtualDeviceSpecReport {
        id: u32,
        name: String,
        direction: &'static str,
        enabled: bool,
        sample_rate_hz: u32,
        channels: u16,
    }

    #[derive(Debug, Serialize)]
    struct VirtualBackendReport {
        backend: &'static str,
        driver_attached: bool,
        warning: Option<String>,
        devices: Vec<VirtualDeviceSpecReport>,
    }

    #[derive(Debug, Serialize)]
    struct DiscoverReport {
        catalog: CatalogSnapshot,
        virtual_backend: VirtualBackendReport,
    }

    fn map_specs(specs: Vec<VirtualDeviceSpec>) -> Vec<VirtualDeviceSpecReport> {
        specs
            .into_iter()
            .map(|d| VirtualDeviceSpecReport {
                id: d.id.0,
                name: d.name,
                direction: match d.direction {
                    DeviceDirection::Input => "input",
                    DeviceDirection::Output => "output",
                },
                enabled: d.enabled,
                sample_rate_hz: d.format.sample_rate_hz,
                channels: d.format.channels,
            })
            .collect()
    }

    let catalog = NativeAudioSourceCatalog::new().snapshot()?;

    #[cfg(target_os = "windows")]
    let virtual_backend = {
        let (backend, warning) = voxid::backend::WindowsVirtualAudioBackend::open_default();
        VirtualBackendReport {
            backend: "windows-shm",
            driver_attached: backend.is_driver_attached(),
            warning,
            devices: map_specs(backend.list_devices()),
        }
    };
    #[cfg(target_os = "linux")]
    let virtual_backend = {
        let (backend, warning) = voxid_pipewire::linux::PipeWireBackend::open_default();
        VirtualBackendReport {
            backend: "pipewire",
            driver_attached: backend.is_daemon_connected(),
            warning,
            devices: map_specs(backend.list_devices()),
        }
    };
    #[cfg(target_os = "macos")]
    let virtual_backend = {
        let hal_dir = match std::env::var_os("VOXID_HAL_DIR") {
            Some(val) if !val.is_empty() => std::path::PathBuf::from(val),
            _ => std::path::PathBuf::from(voxid::driver::HAL_PLUGIN_DIR),
        };
        let bundle_warning = match voxid::driver::inspect::inspect_installed_bundle(&hal_dir) {
            voxid::driver::DriverInstallState::Installed(bundle)
                if bundle.protocol_version == voxid::driver::SHM_PROTOCOL_VERSION =>
            {
                None
            }
            voxid::driver::DriverInstallState::Installed(bundle) => Some(format!(
                "Voxid.driver protocol version {} does not match engine protocol version {}",
                bundle.protocol_version,
                voxid::driver::SHM_PROTOCOL_VERSION
            )),
            voxid::driver::DriverInstallState::NotInstalled
            | voxid::driver::DriverInstallState::NotApplicable => Some(format!(
                "Voxid.driver is not installed at {}",
                hal_dir.display()
            )),
        };

        let shm_res = if let Some(path) = std::env::var_os("VOXID_TEST_SHM_FILE") {
            voxid::backend::MacOsShmAudioBackend::inspect_file(path)
        } else {
            voxid::backend::MacOsShmAudioBackend::inspect_default()
        };

        match shm_res {
            Ok(snapshot) if !snapshot.header_valid => VirtualBackendReport {
                backend: "macos-shm",
                driver_attached: false,
                warning: Some(format!(
                    "SHM arena header is invalid (protocol_version={})",
                    snapshot.protocol_version
                )),
                devices: Vec::new(),
            },
            Ok(snapshot) if !snapshot.peer_alive => VirtualBackendReport {
                backend: "macos-shm",
                driver_attached: false,
                warning: Some("SHM peer_alive is false (audio engine is not running)".to_string()),
                devices: Vec::new(),
            },
            Ok(snapshot) => {
                let driver_attached = bundle_warning.is_none();
                VirtualBackendReport {
                    backend: "macos-shm",
                    driver_attached,
                    warning: bundle_warning,
                    devices: map_specs(snapshot.devices),
                }
            }
            Err(err) => VirtualBackendReport {
                backend: "macos-shm",
                driver_attached: false,
                warning: Some(err.to_string()),
                devices: Vec::new(),
            },
        }
    };
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    let virtual_backend = VirtualBackendReport {
        backend: "memory",
        driver_attached: false,
        warning: None,
        devices: Vec::new(),
    };

    let report = DiscoverReport {
        catalog,
        virtual_backend,
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!(
        "capabilities\tinputs={}\toutputs={}\tapps={}\tsystem_audio={}",
        report.catalog.capabilities.supports_physical_inputs,
        report.catalog.capabilities.supports_physical_outputs,
        report.catalog.capabilities.supports_application_audio,
        report.catalog.capabilities.supports_system_audio
    );
    for dev in &report.catalog.physical_inputs {
        println!(
            "physical_input\t{}\t{}ch\t{}Hz\tdefault={}\t{}",
            dev.uid, dev.channels, dev.sample_rate_hz, dev.is_default, dev.name
        );
    }
    for dev in &report.catalog.physical_outputs {
        println!(
            "physical_output\t{}\t{}ch\t{}Hz\tdefault={}\t{}",
            dev.uid, dev.channels, dev.sample_rate_hz, dev.is_default, dev.name
        );
    }
    println!(
        "virtual_backend\t{}\tattached={}\tdevices={}",
        report.virtual_backend.backend,
        report.virtual_backend.driver_attached,
        report.virtual_backend.devices.len()
    );
    if let Some(warning) = &report.virtual_backend.warning {
        println!("virtual_backend_warning\t{warning}");
    }
    for dev in &report.virtual_backend.devices {
        println!(
            "virtual_{}\t{}\tenabled={}\t{}ch\t{}Hz\t{}",
            dev.direction, dev.id, dev.enabled, dev.channels, dev.sample_rate_hz, dev.name
        );
    }
    Ok(())
}

fn load_or_default(path: &Path) -> CliResult<(VoxidConfig, bool)> {
    Ok(match vfs::load_config(path)? {
        Some(config) => (config, true),
        None => (VoxidConfig::default(), false),
    })
}

/// The state of the audio, with what to do when it has stopped (root ADR 0289).
fn render_audio_state(diagnostics: &IoDiagnosticsSnapshot) -> String {
    let state = diagnostics.io_state;
    let closed = diagnostics
        .recording_closed
        .then_some(RECORDING_CLOSED_TEXT);
    let texts: Vec<&str> = state.stopped_text().into_iter().chain(closed).collect();
    let name = state.name();
    if texts.is_empty() {
        format!("audio_state: {name}")
    } else {
        format!("audio_state: {name} ({})", texts.join(" "))
    }
}

fn render_status(
    path: &Path,
    config: &VoxidConfig,
    exists: bool,
    live: Option<&AudioEngineStatus>,
) -> String {
    let count_enabled = |flags: Vec<bool>| flags.iter().filter(|e| **e).count();
    let mut status = [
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
    if let Some(live) = live {
        for (key, value) in [
            ("recording_output_path", &live.recording_output_path),
            ("recording_error", &live.recording_error),
        ] {
            if let Some(value) = value {
                let _ = writeln!(status, "{key}: {value}");
            }
        }
    }
    status.push_str(&render_devices(config, None));
    status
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

fn save_recording_dir(path: &Path, output_dir: Option<String>) -> CliResult<()> {
    let lock = lock_config(path)?;
    let (mut config, _) = load_or_default(path)?;
    config.recording.output_dir = output_dir;
    Ok(lock.save_config(&config)?)
}

fn run_record(path: &Path, command: RecordCommand) -> CliResult<()> {
    match command {
        RecordCommand::Start { target } => {
            let parsed = target.as_deref().map(parse_recording_target).transpose()?;
            engine_cmd::send_live_command(IpcRequest::StartRecording { target: parsed })
        }
        RecordCommand::Stop => engine_cmd::send_live_command(IpcRequest::StopRecording),
        RecordCommand::Repair { files, write } => record_repair_cmd::run_repair(&files, write),
        RecordCommand::Dir {
            path: dir_arg,
            reset,
        } => {
            if reset {
                save_recording_dir(path, None)?;
                engine_cmd::notify_live_engine(IpcRequest::SetRecordingOutputDir {
                    output_dir: None,
                })?;
                println!("{}", vfs::resolve_recording_dir(path, None).display());
                Ok(())
            } else if let Some(dir) = dir_arg {
                save_recording_dir(path, Some(dir.clone()))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use voxid::engine::IoState;

    #[test]
    fn adr0289_i9_status_tells_why_there_is_no_audio() {
        let line = |io_state, recording_closed| {
            render_audio_state(&IoDiagnosticsSnapshot {
                io_state,
                recording_closed,
                ..IoDiagnosticsSnapshot::default()
            })
        };
        assert_eq!(line(IoState::Running, false), "audio_state: running");
        assert_eq!(
            line(IoState::Running, true),
            "audio_state: running (Recording stopped because audio stopped.)"
        );
        assert_eq!(
            line(IoState::Rebuilding, true),
            "audio_state: rebuilding (Audio stopped unexpectedly. Voxid is starting it again. \
             Recording stopped because audio stopped.)"
        );
    }
}
