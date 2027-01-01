//! Mixer, group, send, and snapshot CLI subcommands and transactional config+IPC sync
//! (docs/adr/0010-cli-mixer-group-send-commands.md).

use std::fs;
use std::io;
use std::path::Path;

use clap::{Subcommand, ValueEnum};
use voxid::config::{
    DuckingTarget, GroupKind, InputSoloMode, SendTap, SidechainDuckingConfig, VoxidConfig,
};
use voxid::config_merge::merge_unsaved;
use voxid::edit::{self, DeviceKind, DuckingRuleUpdate};
use voxid::engine::{IpcRequest, with_stops_of};
use voxid::fs::{self as vfs, CONFIG_LOCK_WAIT, ConfigLock};

use crate::engine_cmd::{self, CliResult, EngineRefusal, ToggleState};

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
    Output,
}

impl From<GroupKindArg> for GroupKind {
    fn from(arg: GroupKindArg) -> Self {
        match arg {
            GroupKindArg::Dca => GroupKind::Dca,
            GroupKindArg::Link => GroupKind::Link,
            GroupKindArg::Output => GroupKind::Output,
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

#[derive(Debug, Subcommand)]
pub enum DuckingCommand {
    #[command(about = "List configured sidechain ducking rules")]
    List,
    #[command(about = "Add a new sidechain ducking rule")]
    Add {
        #[arg(long, help = "Unique ducking rule id")]
        id: String,
        #[arg(long, value_name = "INPUT_ID", help = "Trigger input device id")]
        trigger: String,
        #[arg(
            long,
            value_name = "input:<id>|bus:<id>",
            help = "Target input or output bus (e.g. bus:bgm or input:bgm)"
        )]
        target: String,
        #[arg(
            long,
            allow_negative_numbers = true,
            default_value_t = -30.0,
            help = "Sidechain trigger threshold in dB"
        )]
        threshold_db: f32,
        #[arg(
            long,
            allow_negative_numbers = true,
            default_value_t = -18.0,
            help = "Maximum attenuation range in dB (-60.0..=0.0)"
        )]
        range_db: f32,
        #[arg(long, default_value_t = 4.0, help = "Compression ratio (1.0..=20.0)")]
        ratio: f32,
        #[arg(long, default_value_t = 10.0, help = "Attack time in ms")]
        attack_ms: f32,
        #[arg(long, default_value_t = 150.0, help = "Hold time in ms")]
        hold_ms: f32,
        #[arg(long, default_value_t = 300.0, help = "Release time in ms")]
        release_ms: f32,
    },
    #[command(about = "Update parameters of an existing ducking rule")]
    Set {
        #[arg(help = "Ducking rule id")]
        id: String,
        #[arg(long, value_name = "INPUT_ID", help = "Trigger input device id")]
        trigger: Option<String>,
        #[arg(
            long,
            value_name = "input:<id>|bus:<id>",
            help = "Target input or output bus"
        )]
        target: Option<String>,
        #[arg(long, allow_negative_numbers = true, help = "Trigger threshold in dB")]
        threshold_db: Option<f32>,
        #[arg(long, allow_negative_numbers = true, help = "Max attenuation in dB")]
        range_db: Option<f32>,
        #[arg(long, help = "Compression ratio")]
        ratio: Option<f32>,
        #[arg(long, help = "Attack time in ms")]
        attack_ms: Option<f32>,
        #[arg(long, help = "Hold time in ms")]
        hold_ms: Option<f32>,
        #[arg(long, help = "Release time in ms")]
        release_ms: Option<f32>,
    },
    #[command(about = "Enable a sidechain ducking rule")]
    Enable {
        #[arg(help = "Ducking rule id")]
        id: String,
    },
    #[command(about = "Disable a sidechain ducking rule")]
    Disable {
        #[arg(help = "Ducking rule id")]
        id: String,
    },
    #[command(about = "Remove a sidechain ducking rule")]
    Remove {
        #[arg(help = "Ducking rule id")]
        id: String,
    },
}

/// Applies `edit_fn` to `config.toml` and notifies the live engine; undoes the change if the
/// engine refuses it (root ADR 0247).
///
/// `edit_fn` runs under the [`ConfigLock`], so it must not wait for the daemon or for input.
pub fn modify_and_sync(
    path: &Path,
    edit_fn: impl FnOnce(&VoxidConfig) -> CliResult<VoxidConfig>,
    request: IpcRequest,
) -> CliResult<()> {
    let change = ConfigChange::apply(path, |lock, config| {
        let next = edit_fn(config)?;
        lock.save_config(&next)?;
        Ok(next)
    })?;
    change.notify_or_undo(request)
}

/// Takes the lock under which a command reads and changes `config.toml` (root ADR 0247).
pub fn lock_config(path: &Path) -> CliResult<ConfigLock> {
    Ok(ConfigLock::acquire(path, CONFIG_LOCK_WAIT)?)
}

/// A finished change of `config.toml` that the live engine may still refuse (root ADR 0247).
#[must_use]
pub struct ConfigChange<'a> {
    path: &'a Path,
    original: Option<Vec<u8>>,
    before: VoxidConfig,
    written: Option<Vec<u8>>,
    after: VoxidConfig,
}

impl<'a> ConfigChange<'a> {
    /// Runs `write` with the current configuration under the lock. `write` saves the change and
    /// returns the configuration that it saved.
    pub fn apply(
        path: &'a Path,
        write: impl FnOnce(&ConfigLock, &VoxidConfig) -> CliResult<VoxidConfig>,
    ) -> CliResult<Self> {
        let lock = lock_config(path)?;
        let original = read_optional_bytes(path)?;
        let before = lock.load_config()?.unwrap_or_default();
        let after = write(&lock, &before)?;
        let written = read_optional_bytes(path)?;
        Ok(Self {
            path,
            original,
            before,
            written,
            after,
        })
    }

    /// Sends `request` to the live engine without the lock, and undoes the change on failure. The
    /// OFF and mutes stay when the engine has applied them (root ADR 0287).
    pub fn notify_or_undo(self, request: IpcRequest) -> CliResult<()> {
        let has_older_form = matches!(request, IpcRequest::DevicesEnabled { .. });
        let mut answer = engine_cmd::notify_live_engine(request);
        // A daemon from before root ADR 0301 does not know the request, but reads the file.
        if has_older_form
            && let Err(err) = &answer
            && let Some(refusal) = err.downcast_ref::<EngineRefusal>()
            && refusal.code == "invalid_request"
        {
            answer = engine_cmd::notify_live_engine(IpcRequest::ReloadConfig);
        }
        let Err(err) = answer else {
            return Ok(());
        };
        let refusal = err.downcast_ref::<EngineRefusal>();
        let keeps_stops = refusal.is_some_and(|refusal| refusal.code == "only_stops_applied");
        if self.undo(keeps_stops).is_err() {
            eprintln!(
                "voxid: warning: could not undo the change in `{}`",
                self.path.display()
            );
        }
        Err(err)
    }

    /// Takes back this change and keeps what other programs have changed since.
    fn undo(&self, keeps_stops: bool) -> CliResult<()> {
        let before = if keeps_stops {
            with_stops_of(&self.before, &self.after)?
        } else {
            self.before.clone()
        };
        let lock = lock_config(self.path)?;
        if read_optional_bytes(self.path)? == self.written {
            if keeps_stops {
                return Ok(lock.save_config(&before)?);
            }
            return Ok(restore_optional_bytes(self.path, self.original.as_deref())?);
        }
        // Another program deleted the file, and the change with it.
        let Some(current) = lock.load_config()? else {
            return Ok(());
        };
        let undone = merge_unsaved(&self.after, &before, &current)?;
        lock.save_config(&undone.config)?;
        if undone.dropped_keys.is_empty() {
            Ok(())
        } else {
            Err(format!("still changed: {}", undone.dropped_keys.join(", ")).into())
        }
    }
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
                    GroupKind::Output => "output",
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

fn parse_ducking_target(raw: &str) -> CliResult<DuckingTarget> {
    if let Some(id) = raw.strip_prefix("bus:") {
        if id.is_empty() {
            return Err("ducking target `bus:` requires a non-empty output bus id".into());
        }
        Ok(DuckingTarget::OutputBus(id.to_string()))
    } else if let Some(id) = raw.strip_prefix("input:") {
        if id.is_empty() {
            return Err("ducking target `input:` requires a non-empty input id".into());
        }
        Ok(DuckingTarget::Input(id.to_string()))
    } else {
        Err(format!("invalid ducking target `{raw}`; expected `input:<id>` or `bus:<id>`").into())
    }
}

fn format_ducking_target(target: &DuckingTarget) -> String {
    match target {
        DuckingTarget::Input(id) => format!("input:{id}"),
        DuckingTarget::OutputBus(id) => format!("bus:{id}"),
    }
}

pub fn run_ducking(path: &Path, command: DuckingCommand) -> CliResult<()> {
    match command {
        DuckingCommand::List => {
            let config = vfs::load_config(path)?.unwrap_or_default().normalized();
            for r in &config.ducking {
                let state = if r.enabled { "enabled" } else { "disabled" };
                println!(
                    "{}\t{state}\ttrigger:{}\ttarget:{}\tthresh:{:+.1} dB\trange:{:+.1} dB\tratio:{:.1}:1\tA:{:.1}ms\tH:{:.1}ms\tR:{:.1}ms",
                    r.id,
                    r.trigger_source_id,
                    format_ducking_target(&r.target_id),
                    r.threshold_db,
                    r.range_db,
                    r.ratio,
                    r.attack_ms,
                    r.hold_ms,
                    r.release_ms,
                );
            }
            Ok(())
        }
        DuckingCommand::Add {
            id,
            trigger,
            target,
            threshold_db,
            range_db,
            ratio,
            attack_ms,
            hold_ms,
            release_ms,
        } => {
            let target_id = parse_ducking_target(&target)?;
            let rule = SidechainDuckingConfig {
                id,
                enabled: true,
                trigger_source_id: trigger,
                target_id,
                threshold_db,
                range_db,
                ratio,
                attack_ms,
                hold_ms,
                release_ms,
            };
            modify_and_sync(
                path,
                |config| Ok(edit::add_ducking_rule(config, rule)?),
                IpcRequest::ReloadConfig,
            )
        }
        DuckingCommand::Set {
            id,
            trigger,
            target,
            threshold_db,
            range_db,
            ratio,
            attack_ms,
            hold_ms,
            release_ms,
        } => {
            let target_id = target.as_deref().map(parse_ducking_target).transpose()?;
            let update = DuckingRuleUpdate {
                trigger_source_id: trigger,
                target_id,
                enabled: None,
                threshold_db,
                range_db,
                ratio,
                attack_ms,
                hold_ms,
                release_ms,
            };
            modify_and_sync(
                path,
                |config| Ok(edit::set_ducking_rule(config, &id, update)?),
                IpcRequest::ReloadConfig,
            )
        }
        DuckingCommand::Enable { id } => modify_and_sync(
            path,
            |config| Ok(edit::set_ducking_rule_enabled(config, &id, true)?),
            IpcRequest::ReloadConfig,
        ),
        DuckingCommand::Disable { id } => modify_and_sync(
            path,
            |config| Ok(edit::set_ducking_rule_enabled(config, &id, false)?),
            IpcRequest::ReloadConfig,
        ),
        DuckingCommand::Remove { id } => modify_and_sync(
            path,
            |config| Ok(edit::remove_ducking_rule(config, &id)?),
            IpcRequest::ReloadConfig,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use voxid::config::{InputDevice, OutputDevice};

    #[test]
    fn adr0247_i1_no_other_writer_enters_between_the_read_and_the_write() {
        let dir = std::env::temp_dir().join(format!("vx247-between-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        let change = ConfigChange::apply(&path, |lock, config| {
            assert!(matches!(
                ConfigLock::acquire(&path, Duration::ZERO),
                Err(vfs::FsError::ConfigBusy { .. })
            ));
            let mut next = config.clone();
            next.inputs.push(InputDevice::new("mic-1", "Mic 1"));
            lock.save_config(&next)?;
            Ok(next)
        })
        .unwrap();
        ConfigLock::acquire(&path, Duration::ZERO).unwrap();
        change.undo(false).unwrap();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0039_a3_cli_ducking_crud_updates_config_toml() {
        let dir = std::env::temp_dir().join(format!("voxid-adr0039-cli-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");

        let mut cfg = VoxidConfig::default();
        cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
        cfg.outputs.push(OutputDevice::new("bgm", "BGM Bus"));
        vfs::save_config(&cfg_path, &cfg).unwrap();

        run_ducking(
            &cfg_path,
            DuckingCommand::Add {
                id: "mic-ducks-bgm".to_string(),
                trigger: "mic-1".to_string(),
                target: "bus:bgm".to_string(),
                threshold_db: -30.0,
                range_db: -18.0,
                ratio: 4.0,
                attack_ms: 10.0,
                hold_ms: 150.0,
                release_ms: 300.0,
            },
        )
        .unwrap();
        let loaded = vfs::load_config(&cfg_path).unwrap().unwrap();
        assert_eq!(loaded.ducking.len(), 1);
        assert_eq!(loaded.ducking[0].id, "mic-ducks-bgm");
        assert_eq!(
            loaded.ducking[0].target_id,
            DuckingTarget::OutputBus("bgm".to_string())
        );

        run_ducking(
            &cfg_path,
            DuckingCommand::Set {
                id: "mic-ducks-bgm".to_string(),
                trigger: None,
                target: None,
                threshold_db: Some(-26.0),
                range_db: Some(-12.0),
                ratio: None,
                attack_ms: None,
                hold_ms: None,
                release_ms: None,
            },
        )
        .unwrap();
        let loaded = vfs::load_config(&cfg_path).unwrap().unwrap();
        assert_eq!(loaded.ducking[0].threshold_db, -26.0);
        assert_eq!(loaded.ducking[0].range_db, -12.0);

        run_ducking(
            &cfg_path,
            DuckingCommand::Disable {
                id: "mic-ducks-bgm".to_string(),
            },
        )
        .unwrap();
        assert!(!vfs::load_config(&cfg_path).unwrap().unwrap().ducking[0].enabled);

        run_ducking(
            &cfg_path,
            DuckingCommand::Enable {
                id: "mic-ducks-bgm".to_string(),
            },
        )
        .unwrap();
        assert!(vfs::load_config(&cfg_path).unwrap().unwrap().ducking[0].enabled);

        run_ducking(&cfg_path, DuckingCommand::List).unwrap();

        run_ducking(
            &cfg_path,
            DuckingCommand::Remove {
                id: "mic-ducks-bgm".to_string(),
            },
        )
        .unwrap();
        assert!(
            vfs::load_config(&cfg_path)
                .unwrap()
                .unwrap()
                .ducking
                .is_empty()
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
