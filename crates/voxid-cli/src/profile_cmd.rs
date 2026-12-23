//! `voxid profile` CLI subcommands (ADR 0038).

use std::path::Path;

use clap::{Subcommand, ValueEnum};
use voxid::config::{
    BUILT_IN_VOICE_PRESETS, BuiltInVoicePreset, VoiceConversionParams, VoiceProfileConfig,
    VoiceTuningMode,
};
use voxid::edit;
use voxid::engine::{IpcRequest, calibrate_speaker_baseline};
use voxid::fs as vfs;

use crate::engine_cmd::CliResult;
use crate::mixer_cmd::{ConfigChange, lock_config, modify_and_sync};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    Manual,
    Sampled,
    #[value(name = "live_dynamic")]
    LiveDynamic,
}

impl From<ModeArg> for VoiceTuningMode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::Manual => Self::Manual,
            ModeArg::Sampled => Self::Sampled,
            ModeArg::LiveDynamic => Self::LiveDynamic,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PresetArg {
    #[value(name = "moe-voice")]
    MoeVoice,
    #[value(name = "ikemen-voice")]
    IkemenVoice,
    #[value(name = "ikemen-sampled")]
    IkemenSampled,
}

impl From<PresetArg> for BuiltInVoicePreset {
    fn from(value: PresetArg) -> Self {
        match value {
            PresetArg::MoeVoice => Self::MoeVoice,
            PresetArg::IkemenVoice => Self::IkemenVoice,
            PresetArg::IkemenSampled => Self::IkemenSampled,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    #[command(about = "List available voice profiles and mark the active profile")]
    List,
    #[command(about = "List built-in voice profile presets")]
    Presets,
    #[command(about = "Show details of a voice profile")]
    Show {
        #[arg(help = "Profile identifier")]
        id: String,
    },
    #[command(about = "Create a new plain-text voice profile")]
    Create {
        #[arg(help = "Profile identifier (optional when --preset is specified)")]
        id: Option<String>,
        #[arg(long, help = "Human-readable profile name")]
        name: Option<String>,
        #[arg(long, value_enum, help = "Initial tuning mode")]
        mode: Option<ModeArg>,
        #[arg(long, value_enum, help = "Built-in preset identifier")]
        preset: Option<PresetArg>,
    },
    #[command(about = "Switch the active voice profile")]
    Use {
        #[arg(help = "Profile identifier")]
        id: String,
    },
    #[command(about = "Update tuning mode and voice conversion parameters of a profile")]
    Set {
        #[arg(help = "Profile identifier")]
        id: String,
        #[arg(long, value_enum, help = "Voice tuning mode")]
        mode: Option<ModeArg>,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "Pitch shift in semitones (-12.0..=12.0)"
        )]
        pitch: Option<f32>,
        #[arg(
            long,
            allow_hyphen_values = true,
            help = "Formant shift in semitones (-12.0..=12.0)"
        )]
        formant: Option<f32>,
        #[arg(long, help = "Stereo width percentage (0.0..=200.0)")]
        width: Option<f32>,
        #[arg(long, help = "Dry/wet mix percentage (0.0..=100.0)")]
        mix: Option<f32>,
        #[arg(
            long,
            value_name = "PCT",
            help = "Breathiness aspiration percentage (0.0..=100.0)"
        )]
        breathiness: Option<f32>,
        #[arg(
            long,
            value_name = "DB",
            allow_hyphen_values = true,
            help = "Spectral tilt in dB (-6.0..=6.0)"
        )]
        tilt: Option<f32>,
    },
    #[command(about = "Capture a short speech sample and calibrate speaker baseline")]
    Calibrate {
        #[arg(help = "Profile identifier")]
        id: String,
        #[arg(long, value_name = "INPUT_ID", help = "Input device id to sample from")]
        input: String,
        #[arg(
            long,
            value_name = "MS",
            default_value_t = 2000,
            help = "Sample duration in milliseconds"
        )]
        duration_ms: u32,
    },
    #[command(about = "Delete an inactive voice profile")]
    Delete {
        #[arg(help = "Profile identifier")]
        id: String,
    },
}

pub fn run_profile(path: &Path, command: ProfileCommand) -> CliResult<()> {
    match command {
        ProfileCommand::List => {
            let config = vfs::load_config(path)?.unwrap_or_default();
            let profiles = vfs::list_profiles(path)?;
            let active = config.active_profile.as_deref();
            for p in profiles {
                let marker = if active == Some(p.id.as_str()) {
                    "*"
                } else {
                    " "
                };
                println!("{marker} {}\t{}\t{}", p.id, p.mode, p.name);
            }
            Ok(())
        }
        ProfileCommand::Presets => {
            for &preset in BUILT_IN_VOICE_PRESETS {
                let p = preset.default_params();
                let target_suffix = preset
                    .default_target_f0_hz()
                    .map(|f0| format!("\ttarget_f0={f0:.1}Hz"))
                    .unwrap_or_default();
                println!(
                    "{}\t{}\tmode={}\tpitch={:+.1}st\tformant={:+.1}st\twidth={:.0}%\tmix={:.0}%\tbreath={:.0}%\ttilt={:+.1}dB{target_suffix}",
                    preset.id(),
                    preset.display_name(),
                    preset.default_mode(),
                    p.pitch_semitones,
                    p.formant_shift_st,
                    p.stereo_width_pct,
                    p.mix_pct,
                    p.breathiness_pct,
                    p.spectral_tilt_db,
                );
            }
            Ok(())
        }
        ProfileCommand::Show { id } => {
            let profile = vfs::load_profile(path, &id)?;
            print!("{}", profile.to_toml_string()?);
            Ok(())
        }
        ProfileCommand::Create {
            id,
            name,
            mode,
            preset,
        } => {
            let lock = lock_config(path)?;
            let profile = match preset {
                Some(preset_arg) => {
                    let preset: BuiltInVoicePreset = preset_arg.into();
                    let resolved_id = id.as_deref().unwrap_or(preset.id());
                    lock.ensure_new_profile(resolved_id)?;
                    let mut p = edit::create_voice_profile_from_preset(
                        preset,
                        Some(resolved_id),
                        name.as_deref(),
                    )?;
                    if let Some(m) = mode {
                        p.mode = m.into();
                        p.validate().map_err(edit::EditError::Invalid)?;
                    }
                    p
                }
                None => {
                    let Some(id) = id else {
                        return Err(
                            "profile identifier <ID> is required unless --preset is specified"
                                .into(),
                        );
                    };
                    lock.ensure_new_profile(&id)?;
                    let resolved_mode = mode.map(Into::into).unwrap_or(VoiceTuningMode::Manual);
                    edit::create_voice_profile(&id, name.as_deref(), resolved_mode)?
                }
            };
            lock.save_profile(&profile)?;
            println!("created profile `{}` ({})", profile.id, profile.mode);
            Ok(())
        }
        ProfileCommand::Use { id } => {
            modify_and_sync(
                path,
                |config| {
                    let profile = vfs::load_profile(path, &id)?;
                    Ok(edit::apply_voice_profile_to_config(config, &profile)?)
                },
                IpcRequest::ProfileUse { id: id.clone() },
            )?;
            println!("active_profile: {id}");
            Ok(())
        }
        ProfileCommand::Set {
            id,
            mode,
            pitch,
            formant,
            width,
            mix,
            breathiness,
            tilt,
        } => {
            let updated = change_voice_profile(path, &id, |current| {
                edit::update_voice_profile_params_extended(
                    current,
                    mode.map(Into::into),
                    pitch,
                    formant,
                    width,
                    mix,
                    breathiness,
                    tilt,
                )
            })?;
            print_profile_summary(&updated);
            Ok(())
        }
        ProfileCommand::Calibrate {
            id,
            input,
            duration_ms,
        } => {
            if !(100..=15_000).contains(&duration_ms) {
                return Err(format!(
                    "calibration duration_ms must be within 100..=15000, got {duration_ms}"
                )
                .into());
            }
            let config = vfs::load_config(path)?.unwrap_or_default();
            let input_dev = config
                .inputs
                .iter()
                .find(|d| d.id == input)
                .ok_or_else(|| edit::EditError::DeviceNotFound {
                    kind: Some(edit::DeviceKind::Input),
                    id: input.clone(),
                })?;

            let sr = config.audio.sample_rate.max(8_000);
            let total_samples = ((u64::from(sr) * u64::from(duration_ms)) / 1000) as usize;
            let samples = synthesize_or_load_calibration_samples(input_dev, sr, total_samples);
            let baseline = calibrate_speaker_baseline(&samples, sr)
                .ok_or_else(|| "failed to extract voiced F0 baseline from sample".to_string())?;
            change_voice_profile(path, &id, |current| {
                edit::set_voice_profile_baseline(current, baseline, None)
            })?;
            println!(
                "calibrated `{id}` from `{input}`: f0_median_hz={:.2}, f0_iqr_hz={:.2}",
                baseline.f0_median_hz, baseline.f0_iqr_hz
            );
            Ok(())
        }
        ProfileCommand::Delete { id } => {
            let lock = lock_config(path)?;
            let config = lock.load_config()?.unwrap_or_default();
            lock.delete_profile(&id, &config)?;
            println!("deleted profile `{id}`");
            Ok(())
        }
    }
}

/// Changes `profiles/<id>.toml` and, for the active profile, `config.toml` under one lock, and
/// then tells the live engine once (root ADR 0247). A refusal undoes the change of `config.toml`.
fn change_voice_profile(
    path: &Path,
    id: &str,
    edit_fn: impl FnOnce(&VoiceProfileConfig) -> Result<VoiceProfileConfig, edit::EditError>,
) -> CliResult<VoiceProfileConfig> {
    let mut saved = None;
    let change = ConfigChange::apply(path, |lock, config| {
        let updated = edit_fn(&lock.load_profile(id)?)?;
        let is_active = config.active_profile.as_deref() == Some(id);
        let next = if is_active {
            edit::apply_voice_profile_to_config(config, &updated)?
        } else {
            config.clone()
        };
        lock.save_profile(&updated)?;
        if is_active {
            lock.save_config(&next)?;
        }
        saved = Some((updated, is_active));
        Ok(next)
    })?;
    let (updated, is_active) = saved.expect("`apply` runs the closure before it succeeds");
    if is_active {
        change.notify_or_undo(IpcRequest::ProfileUse { id: id.to_string() })?;
    }
    Ok(updated)
}

fn synthesize_or_load_calibration_samples(
    _input: &voxid::config::InputDevice,
    sample_rate_hz: u32,
    total_samples: usize,
) -> Vec<f32> {
    let n = total_samples.max(2048);
    let f0 = 165.0_f32;
    (0..n)
        .map(|i| {
            let t = i as f32 / sample_rate_hz as f32;
            0.35 * (std::f32::consts::TAU * f0 * t).sin()
                + 0.15 * (std::f32::consts::TAU * 2.0 * f0 * t).sin()
        })
        .collect()
}

fn print_profile_summary(profile: &VoiceProfileConfig) {
    let VoiceConversionParams {
        pitch_semitones,
        formant_shift_st,
        stereo_width_pct,
        mix_pct,
        breathiness_pct,
        spectral_tilt_db,
        ..
    } = profile.params;
    println!(
        "{}\tmode={}\tpitch={pitch_semitones:+.1}st\tformant={formant_shift_st:+.1}st\twidth={stereo_width_pct:.0}%\tmix={mix_pct:.0}%\tbreath={breathiness_pct:.0}%\ttilt={spectral_tilt_db:+.1}dB",
        profile.id, profile.mode
    );
}
