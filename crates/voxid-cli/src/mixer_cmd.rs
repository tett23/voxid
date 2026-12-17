//! Mixer, group, send, and snapshot CLI subcommands and transactional config+IPC sync
//! (docs/adr/0010-cli-mixer-group-send-commands.md).

use std::fs;
use std::io;
use std::path::Path;

use clap::{Subcommand, ValueEnum};
use voxid::config::{GroupKind, InputSoloMode, SendTap, VoxidConfig};
use voxid::edit::{self, DeviceKind};
use voxid::engine::IpcRequest;
use voxid::fs as vfs;

use crate::engine_cmd::{self, CliResult, ToggleState};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum SoloArg {
    Off,
    Pfl,
    Afl,
}

impl From<SoloArg> for InputSoloMode {
    fn from(arg: SoloArg) -> Self {
        match arg {
            SoloArg::Off => InputSoloMode::Off,
            SoloArg::Pfl => InputSoloMode::Pfl,
            SoloArg::Afl => InputSoloMode::Afl,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum GroupKindArg {
    Dca,
    Link,
}

impl From<GroupKindArg> for GroupKind {
    fn from(arg: GroupKindArg) -> Self {
        match arg {
            GroupKindArg::Dca => GroupKind::Dca,
            GroupKindArg::Link => GroupKind::Link,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum TapArg {
    Pre,
    Post,
}

impl From<TapArg> for SendTap {
    fn from(arg: TapArg) -> Self {
        match arg {
            TapArg::Pre => SendTap::PreFader,
            TapArg::Post => SendTap::PostFader,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum GroupCommand {
    #[command(about = "List configured channel groups")]
    List,
    #[command(about = "Create a new channel group")]
    Create {
        #[arg(long, help = "Channel group id")]
        id: String,
        #[arg(long, help = "Display name (defaults to the id)")]
        name: Option<String>,
        #[arg(long, value_enum, default_value_t = GroupKindArg::Dca, help = "Channel group kind")]
        kind: GroupKindArg,
    },
    #[command(about = "Delete a channel group")]
    Delete {
        #[arg(long, help = "Channel group id")]
        id: String,
    },
    #[command(about = "Add a device member to a channel group")]
    AddMember {
        #[arg(long, help = "Channel group id")]
        id: String,
        #[arg(long, value_name = "DEVICE_ID", help = "Device id to add")]
        member: String,
    },
    #[command(about = "Remove a device member from a channel group")]
    RemoveMember {
        #[arg(long, help = "Channel group id")]
        id: String,
        #[arg(long, value_name = "DEVICE_ID", help = "Device id to remove")]
        member: String,
    },
    #[command(about = "Enable a channel group")]
    Enable {
        #[arg(long, help = "Channel group id")]
        id: String,
    },
    #[command(about = "Disable a channel group")]
    Disable {
        #[arg(long, help = "Channel group id")]
        id: String,
    },
    #[command(about = "Set channel group master gain in dB")]
    Gain {
        #[arg(long, help = "Channel group id")]
        id: String,
        #[arg(long, allow_negative_numbers = true, help = "Master gain in dB")]
        db: f32,
    },
    #[command(about = "Toggle channel group solo")]
    Solo {
        #[arg(long, help = "Channel group id")]
        id: String,
        #[arg(value_enum, help = "Enable or disable solo")]
        state: ToggleState,
    },
}

#[derive(Debug, Subcommand)]
pub enum SendCommand {
    #[command(about = "List configured mixer sends")]
    List {
        #[arg(long, value_name = "ID", help = "Filter by input device id")]
        input: Option<String>,
        #[arg(long, value_name = "ID", help = "Filter by output bus id")]
        output: Option<String>,
    },
    #[command(about = "Create or update a send from an input to an output bus")]
    Set {
        #[arg(long, value_name = "ID", help = "Source input device id")]
        input: String,
        #[arg(long, value_name = "ID", help = "Destination output bus id")]
        output: String,
        #[arg(long, allow_negative_numbers = true, help = "Send level in dB")]
        db: f32,
        #[arg(long, value_enum, help = "Send tap position (pre or post)")]
        tap: Option<TapArg>,
    },
    #[command(about = "Remove a send between an input and an output bus")]
    Remove {
        #[arg(long, value_name = "ID", help = "Source input device id")]
        input: String,
        #[arg(long, value_name = "ID", help = "Destination output bus id")]
        output: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum SnapshotCommand {
    #[command(about = "List saved mixer snapshots")]
    List,
    #[command(about = "Save current mixer state as a snapshot")]
    Save {
        #[arg(help = "Snapshot id (writes snapshots/<ID>.toml next to config.toml)")]
        id: String,
        #[arg(long, help = "Display name (defaults to the id)")]
        name: Option<String>,
    },
    #[command(about = "Apply a saved snapshot to the current configuration")]
    Apply {
        #[arg(help = "Snapshot id (reads snapshots/<ID>.toml next to config.toml)")]
        id: String,
    },
}

/// Captures `config.toml` bytes, applies `edit_fn`, saves atomically, and notifies
/// the live engine; rolls back `config.toml` if IPC synchronization fails.
pub fn modify_and_sync(
    path: &Path,
    edit_fn: impl FnOnce(&VoxidConfig) -> CliResult<VoxidConfig>,
    request: IpcRequest,
) -> CliResult<()> {
    let original = read_optional_bytes(path)?;
    let config = vfs::load_config(path)?.unwrap_or_default();
    let next = edit_fn(&config)?;
    vfs::save_config(path, &next)?;
    if let Err(err) = engine_cmd::notify_live_engine(request) {
        let _ = restore_optional_bytes(path, original.as_deref());
        return Err(err);
    }
    Ok(())
}

fn read_optional_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn restore_optional_bytes(path: &Path, bytes: Option<&[u8]>) -> io::Result<()> {
    match bytes {
        Some(data) => {
            let dir = match path.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => Path::new("."),
            };
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "config.toml".to_string());
            let tmp = dir.join(format!(".{name}.rollback-{}", std::process::id()));
            fs::write(&tmp, data)?;
            fs::rename(&tmp, path)
        }
        None => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
    }
}

pub fn run_group(path: &Path, command: GroupCommand) -> CliResult<()> {
    match command {
        GroupCommand::List => {
            let config = vfs::load_config(path)?.unwrap_or_default().normalized();
            for g in &config.groups {
                let kind = match g.kind {
                    GroupKind::Dca => "dca",
                    GroupKind::Link => "link",
                };
                let state = if g.enabled { "enabled" } else { "disabled" };
                let members = if g.member_ids.is_empty() {
                    "-".to_string()
                } else {
                    g.member_ids.join(",")
                };
                println!(
                    "{kind}\t{}\t{state}\t{:+.1} dB\t{}\t{}\t{members}",
                    g.id,
                    g.gain_db,
                    if g.mute { "muted" } else { "unmuted" },
                    if g.solo { "solo" } else { "no-solo" },
                );
            }
            Ok(())
        }
        GroupCommand::Create { id, name, kind } => modify_and_sync(
            path,
            |config| {
                let display = name.as_deref().unwrap_or(&id);
                Ok(edit::create_group(config, &id, display, kind.into())?)
            },
            IpcRequest::ReloadConfig,
        ),
        GroupCommand::Delete { id } => modify_and_sync(
            path,
            |config| Ok(edit::delete_group(config, &id)?),
            IpcRequest::ReloadConfig,
        ),
        GroupCommand::AddMember { id, member } => modify_and_sync(
            path,
            |config| Ok(edit::add_group_member(config, &id, &member)?),
            IpcRequest::ReloadConfig,
        ),
        GroupCommand::RemoveMember { id, member } => modify_and_sync(
            path,
            |config| Ok(edit::remove_group_member(config, &id, &member)?),
            IpcRequest::ReloadConfig,
        ),
        GroupCommand::Enable { id } => modify_and_sync(
            path,
            |config| Ok(edit::set_group_enabled(config, &id, true)?),
            IpcRequest::GroupEnabled {
                id: id.clone(),
                enabled: true,
            },
        ),
        GroupCommand::Disable { id } => modify_and_sync(
            path,
            |config| Ok(edit::set_group_enabled(config, &id, false)?),
            IpcRequest::GroupEnabled {
                id: id.clone(),
                enabled: false,
            },
        ),
        GroupCommand::Gain { id, db } => modify_and_sync(
            path,
            |config| Ok(edit::set_group_gain(config, &id, db)?),
            IpcRequest::GroupGain { id: id.clone(), db },
        ),
        GroupCommand::Solo { id, state } => {
            let solo = state.as_bool();
            modify_and_sync(
                path,
                |config| Ok(edit::set_group_solo(config, &id, solo)?),
                IpcRequest::GroupSolo {
                    id: id.clone(),
                    solo,
                },
            )
        }
    }
}

pub fn run_send(path: &Path, command: SendCommand) -> CliResult<()> {
    match command {
        SendCommand::List { input, output } => {
            let config = vfs::load_config(path)?.unwrap_or_default().normalized();
            for s in config.sends.iter().filter(|s| {
                input.as_deref().is_none_or(|id| s.input_id == id)
                    && output.as_deref().is_none_or(|id| s.output_id == id)
            }) {
                let tap = match s.tap {
                    SendTap::PreFader => "pre_fader",
                    SendTap::PostFader => "post_fader",
                };
                println!(
                    "{}\t{}\t{:+.1} dB\t{tap}\t{}",
                    s.input_id,
                    s.output_id,
                    s.level_db,
                    if s.enabled { "enabled" } else { "disabled" }
                );
            }
            Ok(())
        }
        SendCommand::Set {
            input,
            output,
            db,
            tap,
        } => {
            let tap_mode = tap.map(SendTap::from);
            modify_and_sync(
                path,
                |config| Ok(edit::set_send(config, &input, &output, db, tap_mode)?),
                IpcRequest::SendSet {
                    input_id: input.clone(),
                    output_id: output.clone(),
                    level_db: db,
                    tap: tap_mode,
                },
            )
        }
        SendCommand::Remove { input, output } => modify_and_sync(
            path,
            |config| Ok(edit::remove_send(config, &input, &output)?),
            IpcRequest::ReloadConfig,
        ),
    }
}

pub fn run_snapshot(path: &Path, command: SnapshotCommand) -> CliResult<()> {
    match command {
        SnapshotCommand::List => {
            let snapshots = vfs::list_snapshots(path)?;
            for snap in snapshots {
                println!("{}\t{}", snap.id, snap.name);
            }
            Ok(())
        }
        SnapshotCommand::Save { id, name } => {
            let config = vfs::load_config(path)?.unwrap_or_default();
            let display = name.as_deref().unwrap_or(&id);
            let snapshot = edit::capture_snapshot(&config, &id, display)?;
            vfs::save_snapshot(path, &snapshot)?;
            Ok(())
        }
        SnapshotCommand::Apply { id } => modify_and_sync(
            path,
            |config| {
                let snapshot = vfs::load_snapshot(path, &id)?;
                Ok(edit::apply_snapshot(config, &snapshot)?)
            },
            IpcRequest::SnapshotApply { id: id.clone() },
        ),
    }
}

/// Helper to reject `--kind output` on input-only device operations.
pub fn reject_output_kind(kind: Option<DeviceKind>, id: &str) -> CliResult<()> {
    if kind == Some(DeviceKind::Output) {
        return Err(edit::EditError::InputOnlyOperation { id: id.to_string() }.into());
    }
    Ok(())
}
