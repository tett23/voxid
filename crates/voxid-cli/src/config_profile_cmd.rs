//! `voxid config-profile` CLI subcommands (ADR 0167).

use std::path::{Path, PathBuf};

use clap::Subcommand;
use voxid::config::{ConfigProfile, OBS_CROSSFADE_MS_MAX};
use voxid::engine::IpcRequest;
use voxid::fs as vfs;
#[cfg(any(unix, windows))]
use voxid::player::{
    config::{DeckSet, load_player_config},
    diff::deck_edits,
    edit::{PlayerEdit, ProfileOp},
};

use crate::engine_cmd::{CliResult, notify_live_engine};
use crate::mixer_cmd::{ConfigChange, lock_config};
#[cfg(any(unix, windows))]
use crate::player_desk;

#[derive(Debug, Subcommand)]
pub enum ConfigProfileCommand {
    #[command(about = "List available configuration profiles and mark the active profile")]
    List,
    #[command(about = "Save the current audio configuration section as a profile")]
    Save {
        #[arg(help = "Configuration profile identifier")]
        id: String,
        #[arg(long, help = "Human-readable profile name")]
        name: Option<String>,
        #[arg(long, help = "Optional description")]
        description: Option<String>,
        #[arg(long, help = "Include audio sample_rate and buffer_frames override")]
        include_audio: bool,
        #[arg(
            long,
            help = "Set this profile as active_config_profile in config.toml"
        )]
        activate: bool,
        #[arg(long, help = "Overwrite an existing profile with the same id")]
        force: bool,
    },
    #[command(about = "Validate and atomically switch to a configuration profile")]
    Switch {
        #[arg(help = "Configuration profile identifier")]
        id: String,
        #[arg(
            long,
            value_name = "MS",
            help = "Crossfade ramp duration in milliseconds (0.0..=500.0)"
        )]
        crossfade_ms: Option<f32>,
    },
    #[command(about = "Rename a configuration profile and update references")]
    Rename {
        #[arg(help = "Existing configuration profile identifier")]
        id: String,
        #[arg(help = "New configuration profile identifier")]
        new_id: String,
        #[arg(long, help = "Optional new human-readable name")]
        name: Option<String>,
    },
    #[command(about = "Delete an inactive configuration profile (or fall back to inline)")]
    Delete {
        #[arg(help = "Configuration profile identifier")]
        id: String,
        #[arg(
            long,
            help = "Clear active_config_profile to inline mode before deleting"
        )]
        fallback_inline: bool,
    },
    #[command(about = "Export a validated configuration profile to a TOML file")]
    Export {
        #[arg(help = "Configuration profile identifier")]
        id: String,
        #[arg(long, value_name = "PATH", help = "Destination TOML file path")]
        output: PathBuf,
    },
    #[command(about = "Import a validated configuration profile from a TOML file")]
    Import {
        #[arg(help = "Source TOML file path")]
        path: PathBuf,
        #[arg(long, value_name = "ID", help = "Override configuration profile id")]
        id: Option<String>,
        #[arg(
            long,
            value_name = "NAME",
            help = "Override configuration profile name"
        )]
        name: Option<String>,
        #[arg(long, help = "Overwrite an existing profile with the same id")]
        force: bool,
    },
}

pub fn run_config_profile(path: &Path, command: ConfigProfileCommand) -> CliResult<()> {
    match command {
        ConfigProfileCommand::List => {
            let config = vfs::load_config(path)?.unwrap_or_default();
            let profiles = vfs::list_config_profiles(path)?;
            let active = config.active_config_profile.as_deref();
            for p in profiles {
                let marker = if active == Some(p.id.as_str()) {
                    "*"
                } else {
                    " "
                };
                println!("{marker} {}\t{}", p.id, p.name);
            }
            Ok(())
        }
        ConfigProfileCommand::Save {
            id,
            name,
            description,
            include_audio,
            activate,
            force,
        } => {
            let lock = lock_config(path)?;
            let config = lock.load_config()?.unwrap_or_default();
            #[cfg(any(unix, windows))]
            let active = config.active_config_profile.clone();
            let display_name = name.unwrap_or_else(|| id.clone());
            let profile =
                ConfigProfile::from_config(&id, display_name, description, include_audio, &config);
            vfs::save_config_profile_with_overwrite(&lock, &profile, force)?;
            drop(lock);
            #[cfg(any(unix, windows))]
            change_items(path, active.as_deref(), &id, ProfileOp::Save)?;
            if activate {
                let lock = lock_config(path)?;
                let mut next = lock.load_config()?.unwrap_or_default();
                next.active_config_profile = Some(id.clone());
                lock.save_config(&next)?;
            }
            if activate {
                notify_live_engine(IpcRequest::ReloadConfig)?;
            }
            println!("saved configuration profile `{id}`");
            Ok(())
        }
        ConfigProfileCommand::Switch { id, crossfade_ms } => {
            if let Some(ms) = crossfade_ms
                && (!ms.is_finite() || !(0.0..=OBS_CROSSFADE_MS_MAX).contains(&ms))
            {
                return Err(format!(
                    "crossfade_ms `{ms}` must be finite and within 0.0..={OBS_CROSSFADE_MS_MAX}"
                )
                .into());
            }
            let mut profile_name = String::new();
            let change = ConfigChange::apply(path, |lock, current| {
                let (next, profile) = vfs::switch_active_config_profile(lock, current, &id)?;
                profile_name = profile.name;
                Ok(next)
            })?;
            change.notify_or_undo(IpcRequest::ReloadConfig)?;
            println!("switched configuration profile to `{id}` ({profile_name})");
            Ok(())
        }
        ConfigProfileCommand::Rename { id, new_id, name } => {
            let lock = lock_config(path)?;
            let renamed = vfs::rename_config_profile(&lock, &id, &new_id, name.as_deref());
            let (profile, is_config_changed) = match renamed {
                Ok((profile, config)) => (profile, config.is_some()),
                #[cfg(any(unix, windows))]
                Err(error) => match profile_renamed_before(path, &id, &new_id) {
                    // The daemon may not have heard of it either.
                    Some(profile) => (profile, true),
                    None => return Err(error.into()),
                },
                #[cfg(not(any(unix, windows)))]
                Err(error) => return Err(error.into()),
            };
            drop(lock);
            #[cfg(any(unix, windows))]
            {
                // Another program may have taken in the new id without items meanwhile, so this
                // replaces what is there.
                let from = id.clone();
                change_items(path, None, &new_id, ProfileOp::CopyOf { from })?;
                change_items(path, None, &id, ProfileOp::Remove)?;
            }
            if is_config_changed {
                notify_live_engine(IpcRequest::ReloadConfig)?;
            }
            println!("renamed configuration profile `{id}` to `{}`", profile.id);
            Ok(())
        }
        ConfigProfileCommand::Delete {
            id,
            fallback_inline,
        } => {
            let lock = lock_config(path)?;
            let current = lock.load_config()?.unwrap_or_default();
            let updated_cfg = vfs::delete_config_profile(&lock, &id, &current, fallback_inline)?;
            drop(lock);
            #[cfg(any(unix, windows))]
            change_items(
                path,
                updated_cfg.as_ref().map(|_| id.as_str()),
                &id,
                ProfileOp::Remove,
            )?;
            if updated_cfg.is_some() {
                notify_live_engine(IpcRequest::ReloadConfig)?;
                println!("deleted active configuration profile `{id}` (fell back to inline)");
            } else {
                println!("deleted configuration profile `{id}`");
            }
            Ok(())
        }
        ConfigProfileCommand::Export { id, output } => {
            vfs::export_config_profile(path, &id, &output)?;
            println!(
                "exported configuration profile `{id}` to {}",
                output.display()
            );
            Ok(())
        }
        ConfigProfileCommand::Import {
            path: input_path,
            id,
            name,
            force,
        } => {
            // It may replace a profile whose items have not moved yet.
            #[cfg(any(unix, windows))]
            drop(lock_config(path)?);
            let profile = vfs::import_config_profile(
                path,
                vfs::CONFIG_LOCK_WAIT,
                &input_path,
                id.as_deref(),
                name.as_deref(),
                force,
            )?;
            #[cfg(any(unix, windows))]
            take_in_items(path, &profile)?;
            println!(
                "imported configuration profile `{}` ({})",
                profile.id, profile.name
            );
            Ok(())
        }
    }
}

/// The profile `new_id` when an earlier command renamed its file from `id`, but not its items. A
/// profile that has other items is not one.
#[cfg(any(unix, windows))]
fn profile_renamed_before(path: &Path, id: &str, new_id: &str) -> Option<ConfigProfile> {
    if id == new_id || vfs::config_profile_path(path, id).ok()?.exists() {
        return None;
    }
    let profile = vfs::load_config_profile(path, new_id).ok()?;
    let player = load_player_config(path).ok()??;
    let left = player.decks_of(Some(id))?;
    let has_other_items = player
        .decks_of(Some(new_id))
        .is_some_and(|decks| decks != left && *decks != DeckSet::default());
    (!has_other_items).then_some(profile)
}

/// Changes the items of `id` after its file has been changed.
#[cfg(any(unix, windows))]
fn change_items(path: &Path, active: Option<&str>, id: &str, op: ProfileOp) -> CliResult<()> {
    let id = id.to_string();
    player_desk::edit(path, active, &[PlayerEdit::Profile { id, op }])
}

/// Gives the player the items of an imported profile, in place of those that its id had.
#[cfg(any(unix, windows))]
fn take_in_items(path: &Path, profile: &ConfigProfile) -> CliResult<()> {
    let id = Some(profile.id.as_str());
    // Taking the lock makes the profile known to the player.
    drop(lock_config(path)?);
    let player = load_player_config(path)?.unwrap_or_default();
    let known = player.decks_of(id).cloned().unwrap_or_default();
    let (first, last) = deck_edits(&known, &DeckSet::from_config_profile(profile));
    player_desk::edit(path, id, first.iter().chain(&last))
}
