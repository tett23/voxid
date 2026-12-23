//! `voxid chain` CLI subcommands (ADR 0170).

use std::io;
use std::path::{Path, PathBuf};

use clap::{Subcommand, ValueEnum};
use voxid::chain::{
    ChainApplyMode, ChainApplyOptions, ChainExportOptions, ChainSlotMapping, apply_portable_chain,
    check_embedded_voice_profile_conflicts, export_portable_chain, parse_portable_chain,
    summarize_preset,
};
use voxid::config::ConfigProfile;
use voxid::engine::IpcRequest;
use voxid::fs as vfs;

use crate::engine_cmd::CliResult;
use crate::mixer_cmd::{ConfigChange, lock_config};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ChainModeArg {
    Insert,
    Replace,
}

impl From<ChainModeArg> for ChainApplyMode {
    fn from(arg: ChainModeArg) -> Self {
        match arg {
            ChainModeArg::Insert => Self::InsertIntoCurrent,
            ChainModeArg::Replace => Self::ReplaceGraph,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ChainCommand {
    #[command(
        about = "Export the current DSP chain without hardware UIDs, local paths, or secrets"
    )]
    Export {
        #[arg(long, value_name = "FILE", help = "Destination .voxid-chain.toml file")]
        out: PathBuf,
        #[arg(long, value_name = "NAME", help = "Human-readable preset name")]
        name: Option<String>,
        #[arg(long, value_name = "AUTHOR", help = "Author or team name")]
        author: Option<String>,
        #[arg(long, value_name = "TEXT", help = "Short description of the chain")]
        description: Option<String>,
        #[arg(long = "tag", value_name = "TAG", help = "Tag (repeatable)")]
        tags: Vec<String>,
        #[arg(
            long,
            help = "Include recommended howling guard settings in the preset"
        )]
        include_howling_guard: bool,
        #[arg(long, help = "Embed referenced voice profiles in the preset")]
        include_voice_profiles: bool,
    },
    #[command(
        about = "Validate, map slots, and import a portable DSP chain preset from a file or stdin"
    )]
    Import {
        #[arg(
            value_name = "FILE|-",
            help = "Source .voxid-chain.toml path or `-` for stdin"
        )]
        input: String,
        #[arg(
            long = "map",
            value_name = "SLOT=DEV_ID",
            help = "Map an abstract slot ID to a local device ID (repeatable)"
        )]
        maps: Vec<String>,
        #[arg(
            long,
            help = "Validate and print summary without modifying config or daemon"
        )]
        dry_run: bool,
        #[arg(
            long,
            value_name = "ID",
            help = "Save the mapped chain as a new configuration profile (config-profiles/<ID>.toml)"
        )]
        as_config_profile: Option<String>,
        #[arg(
            long,
            value_enum,
            help = "Apply mode: insert into current graph or replace graph"
        )]
        mode: Option<ChainModeArg>,
    },
}

pub fn run_chain(config_path: &Path, command: ChainCommand) -> CliResult<()> {
    match command {
        ChainCommand::Export {
            out,
            name,
            author,
            description,
            tags,
            include_howling_guard,
            include_voice_profiles,
        } => {
            let config = vfs::load_config(config_path)?.unwrap_or_default();
            let available_voice_profiles = if include_voice_profiles {
                vfs::list_profiles(config_path)?
            } else {
                Vec::new()
            };
            let preset = export_portable_chain(
                &config,
                &ChainExportOptions {
                    name: name.unwrap_or_else(|| "Portable DSP Chain".to_string()),
                    author,
                    description,
                    tags,
                    include_master_eq: None,
                    include_howling_guard,
                    include_voice_profiles,
                    available_voice_profiles,
                },
            )?;
            vfs::save_portable_chain(&out, &preset)?;
            println!(
                "exported portable chain `{}` to {}",
                preset.metadata.name,
                out.display()
            );
            Ok(())
        }
        ChainCommand::Import {
            input,
            maps,
            dry_run,
            as_config_profile,
            mode,
        } => {
            let raw = if input == "-" {
                vfs::read_chain_str_from_reader(io::stdin().lock())
                    .map_err(|err| err.user_message_en())?
            } else {
                vfs::load_portable_chain_text(Path::new(&input))?
            };
            let preset = parse_portable_chain(&raw).map_err(|err| err.user_message_en())?;
            let summary = summarize_preset(&preset);

            if dry_run {
                println!("Preset: {}", summary.name);
                if let Some(ref author) = summary.author {
                    println!("Author: {author}");
                }
                if let Some(ref desc) = summary.description {
                    println!("Description: {desc}");
                }
                println!("{}", summary.included_en);
                if summary.has_master_eq {
                    println!("Includes: master_eq");
                }
                if summary.has_howling_guard {
                    println!("Includes: howling_guard");
                }
                if !summary.embedded_voice_profile_ids.is_empty() {
                    println!(
                        "Embedded voice profiles: {}",
                        summary.embedded_voice_profile_ids.join(", ")
                    );
                }
                if !preset.slots.inputs.is_empty() {
                    let slots: Vec<String> = preset
                        .slots
                        .inputs
                        .iter()
                        .map(|s| format!("{} ({})", s.id, s.label))
                        .collect();
                    println!("Required input slots: {}", slots.join(", "));
                }
                if !preset.slots.outputs.is_empty() {
                    let slots: Vec<String> = preset
                        .slots
                        .outputs
                        .iter()
                        .map(|s| format!("{} ({})", s.id, s.label))
                        .collect();
                    println!("Required output slots: {}", slots.join(", "));
                }
                return Ok(());
            }

            let mapping = parse_slot_mappings(&maps, &preset)?;
            let apply_mode =
                mode.map(ChainApplyMode::from)
                    .unwrap_or(if as_config_profile.is_some() {
                        ChainApplyMode::ReplaceGraph
                    } else {
                        ChainApplyMode::InsertIntoCurrent
                    });
            let existing_profiles = vfs::list_profiles(config_path).unwrap_or_default();

            let change = ConfigChange::apply(config_path, |lock, current| {
                let candidate = apply_portable_chain(
                    current,
                    &preset,
                    &mapping,
                    &ChainApplyOptions {
                        mode: apply_mode,
                        apply_master_eq: true,
                        apply_howling_guard: true,
                    },
                )
                .map_err(|err| err.user_message_en())?;
                let Some(profile_id) = &as_config_profile else {
                    lock.save_config(&candidate)?;
                    return Ok(candidate);
                };
                let profile = ConfigProfile::from_config(
                    profile_id,
                    preset.metadata.name.clone(),
                    preset.metadata.description.clone(),
                    false,
                    &candidate,
                );
                vfs::save_config_profile_with_overwrite(lock, &profile, false)?;
                let (next, _) = vfs::switch_active_config_profile(lock, current, profile_id)?;
                Ok(next)
            })?;
            for conflict in check_embedded_voice_profile_conflicts(&preset, &existing_profiles) {
                eprintln!(
                    "voxid: warning: embedded voice profile `{}` conflicts with existing `{}`; keeping local copy",
                    conflict.id, conflict.existing_name
                );
            }
            change.notify_or_undo(IpcRequest::ReloadConfig)?;
            save_non_conflicting_embedded_profiles(config_path, &preset, &existing_profiles);
            match as_config_profile {
                Some(profile_id) => println!(
                    "imported portable chain `{}` as configuration profile `{profile_id}`",
                    preset.metadata.name
                ),
                None => println!("imported portable chain `{}`", preset.metadata.name),
            }
            Ok(())
        }
    }
}

fn parse_slot_mappings(
    raw_maps: &[String],
    preset: &voxid::chain::PortableChainPreset,
) -> CliResult<ChainSlotMapping> {
    let mut mapping = ChainSlotMapping::default();
    for entry in raw_maps {
        let Some((slot, dev_id)) = entry.split_once('=') else {
            return Err(format!("invalid --map entry `{entry}`: expected SLOT=DEV_ID").into());
        };
        let slot = slot.trim();
        let dev_id = dev_id.trim();
        if slot.is_empty() || dev_id.is_empty() {
            return Err(format!("invalid --map entry `{entry}`: expected SLOT=DEV_ID").into());
        }
        if preset.slots.inputs.iter().any(|s| s.id == slot) {
            mapping.inputs.insert(slot.to_string(), dev_id.to_string());
        } else if preset.slots.outputs.iter().any(|s| s.id == slot) {
            mapping.outputs.insert(slot.to_string(), dev_id.to_string());
        } else {
            return Err(format!("Slot `{slot}` does not exist in this preset.").into());
        }
    }
    Ok(mapping)
}

fn save_non_conflicting_embedded_profiles(
    config_path: &Path,
    preset: &voxid::chain::PortableChainPreset,
    existing: &[voxid::config::VoiceProfileConfig],
) {
    let missing: Vec<_> = preset
        .embedded_voice_profiles
        .iter()
        .filter(|embedded| existing.iter().all(|e| e.id != embedded.id))
        .collect();
    if missing.is_empty() {
        return;
    }
    let lock = match lock_config(config_path) {
        Ok(lock) => lock,
        Err(err) => {
            eprintln!("voxid: warning: failed to save embedded voice profiles: {err}");
            return;
        }
    };
    for embedded in missing {
        // Another program may have made the profile since `existing` was read (root ADR 0247).
        let saved = lock
            .ensure_new_profile(&embedded.id)
            .and_then(|()| lock.save_profile(embedded));
        if let Err(err) = saved {
            eprintln!(
                "voxid: warning: failed to save embedded voice profile `{}`: {err}",
                embedded.id
            );
        }
    }
}
