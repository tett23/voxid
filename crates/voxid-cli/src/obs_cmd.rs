//! CLI subcommand `voxid obs` for OBS WebSocket v5 scene-triggered preset switching (ADR 0161).

use std::path::Path;

use clap::{Subcommand, ValueEnum};
use voxid::config::{ObsDisconnectPolicy, ObsSceneBinding, validate_obs_websocket_config};
use voxid::engine::IpcRequest;
#[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
use voxid::engine::{ObsAuthSource, inspect_auth_source};

use crate::engine_cmd::CliResult;
use crate::load_or_default;
use crate::mixer_cmd::modify_and_sync;

/// Policy argument matching `ObsDisconnectPolicy` for `voxid obs set --on-disconnect`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ObsDisconnectPolicyArg {
    KeepCurrent,
    FallbackSnapshot,
}

impl From<ObsDisconnectPolicyArg> for ObsDisconnectPolicy {
    fn from(arg: ObsDisconnectPolicyArg) -> Self {
        match arg {
            ObsDisconnectPolicyArg::KeepCurrent => Self::KeepCurrent,
            ObsDisconnectPolicyArg::FallbackSnapshot => Self::FallbackSnapshot,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ObsCommand {
    #[command(about = "Show OBS WebSocket configuration and redacted auth status")]
    Status,
    #[command(about = "Update OBS WebSocket connection and safety settings")]
    Set {
        #[arg(long, help = "Enable or disable OBS WebSocket client")]
        enabled: Option<bool>,
        #[arg(
            long,
            value_name = "URL",
            help = "OBS WebSocket v5 endpoint (ws:// or wss://)"
        )]
        url: Option<String>,
        #[arg(
            long,
            value_name = "VAR",
            help = "Environment variable holding the OBS WebSocket password"
        )]
        password_env: Option<String>,
        #[arg(long, help = "Explicitly allow non-loopback ws:// URLs (insecure)")]
        allow_insecure_remote: Option<bool>,
        #[arg(
            long,
            value_name = "MS",
            help = "Crossfade ramp duration in milliseconds (0.0..=500.0)"
        )]
        crossfade_ms: Option<f32>,
        #[arg(long, value_enum, help = "Policy applied when OBS disconnects")]
        on_disconnect: Option<ObsDisconnectPolicyArg>,
        #[arg(
            long,
            value_name = "ID",
            help = "Opt-in fallback snapshot id when on_disconnect = fallback_snapshot"
        )]
        fallback_snapshot: Option<String>,
    },
    #[command(about = "Bind an OBS program scene name to a snapshot and/or profile")]
    Bind {
        #[arg(long, value_name = "NAME", help = "OBS program scene name")]
        scene: String,
        #[arg(long, value_name = "ID", help = "Target snapshot id")]
        snapshot: Option<String>,
        #[arg(long, value_name = "ID", help = "Target voice profile id")]
        profile: Option<String>,
    },
    #[command(about = "Remove a scene binding by OBS scene name")]
    Unbind {
        #[arg(long, value_name = "NAME", help = "OBS program scene name")]
        scene: String,
    },
    #[command(about = "List configured OBS scene-to-preset bindings")]
    ListBindings,
}

pub fn run_obs(path: &Path, command: ObsCommand) -> CliResult<()> {
    match command {
        ObsCommand::Status => {
            let (config, _) = load_or_default(path)?;
            let obs = &config.obs_websocket;
            let auth_desc = {
                #[cfg(all(feature = "ipc", not(target_arch = "wasm32")))]
                {
                    match inspect_auth_source(obs) {
                        ObsAuthSource::None => "none",
                        ObsAuthSource::EnvSet => "env (set)",
                        ObsAuthSource::EnvUnset => "env (unset)",
                        ObsAuthSource::KeychainRef => "keychain ([REDACTED])",
                        ObsAuthSource::InlineRedacted => "inline ([REDACTED])",
                    }
                }
                #[cfg(not(all(feature = "ipc", not(target_arch = "wasm32"))))]
                {
                    "unavailable"
                }
            };
            let policy = match obs.on_disconnect {
                ObsDisconnectPolicy::KeepCurrent => "keep_current",
                ObsDisconnectPolicy::FallbackSnapshot => "fallback_snapshot",
            };
            println!("enabled: {}", obs.enabled);
            println!("url: {}", obs.url);
            println!("allow_insecure_remote: {}", obs.allow_insecure_remote);
            println!("auth: {auth_desc}");
            if let Some(ref var_name) = obs.password_env {
                let is_set = std::env::var_os(var_name).is_some_and(|v| !v.is_empty());
                println!(
                    "password_env: {var_name} ({})",
                    if is_set { "set" } else { "unset" }
                );
            } else {
                println!("password_env: (none)");
            }
            println!(
                "password: {}",
                if obs.password.is_some() {
                    "[REDACTED]"
                } else {
                    "(none)"
                }
            );
            println!("crossfade_ms: {:.1}", obs.crossfade_ms);
            println!("on_disconnect: {policy}");
            if let Some(ref fb) = obs.fallback_snapshot {
                println!("fallback_snapshot: {fb}");
            }
            println!("scene_bindings: {}", obs.scene_bindings.len());
            Ok(())
        }
        ObsCommand::Set {
            enabled,
            url,
            password_env,
            allow_insecure_remote,
            crossfade_ms,
            on_disconnect,
            fallback_snapshot,
        } => modify_and_sync(
            path,
            |config| {
                let mut next = config.clone();
                if let Some(v) = enabled {
                    next.obs_websocket.enabled = v;
                }
                if let Some(v) = url {
                    next.obs_websocket.url = v;
                }
                if let Some(v) = password_env {
                    let trimmed = v.trim();
                    next.obs_websocket.password_env =
                        (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                if let Some(v) = allow_insecure_remote {
                    next.obs_websocket.allow_insecure_remote = v;
                }
                if let Some(v) = crossfade_ms {
                    next.obs_websocket.crossfade_ms = v;
                }
                if let Some(v) = on_disconnect {
                    next.obs_websocket.on_disconnect = v.into();
                }
                if let Some(v) = fallback_snapshot {
                    let trimmed = v.trim();
                    next.obs_websocket.fallback_snapshot =
                        (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                validate_obs_websocket_config(&next.obs_websocket).map_err(|e| format!("{e}"))?;
                Ok(next)
            },
            IpcRequest::ReloadConfig,
        ),
        ObsCommand::Bind {
            scene,
            snapshot,
            profile,
        } => modify_and_sync(
            path,
            |config| {
                let mut next = config.clone();
                let scene_trimmed = scene.trim().to_string();
                let binding = ObsSceneBinding {
                    scene_name: scene_trimmed.clone(),
                    snapshot_id: snapshot
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                    profile_id: profile
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                };
                next.obs_websocket.scene_bindings.push(binding);
                validate_obs_websocket_config(&next.obs_websocket).map_err(|e| format!("{e}"))?;
                Ok(next)
            },
            IpcRequest::ReloadConfig,
        ),
        ObsCommand::Unbind { scene } => modify_and_sync(
            path,
            |config| {
                let mut next = config.clone();
                let before = next.obs_websocket.scene_bindings.len();
                next.obs_websocket
                    .scene_bindings
                    .retain(|b| b.scene_name != scene);
                if next.obs_websocket.scene_bindings.len() == before {
                    return Err(format!("no OBS scene binding found for `{scene}`").into());
                }
                Ok(next)
            },
            IpcRequest::ReloadConfig,
        ),
        ObsCommand::ListBindings => {
            let (config, _) = load_or_default(path)?;
            for binding in &config.obs_websocket.scene_bindings {
                let snap = binding.snapshot_id.as_deref().unwrap_or("-");
                let prof = binding.profile_id.as_deref().unwrap_or("-");
                println!("{}\tsnapshot={snap}\tprofile={prof}", binding.scene_name);
            }
            Ok(())
        }
    }
}
