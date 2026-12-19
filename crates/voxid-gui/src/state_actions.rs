//! Typed state transitions (`StateAction`) and pure reducer (`reduce`) for
//! `VoxidApp` (docs/adr/0158-declarative-state-reconciler-architecture.md).

use voxid::config::{
    AudioGraphConfig, GraphNodeKind, HowlingProtectionMode, InputChannelMode, InputSoloMode,
    MixerSend, ParametricEqConfig, SendTap as ConfigSendTap, VoxidConfig,
};
use voxid::edit::{self, DeviceKind, EditError};
use voxid::engine::EngineError;
use voxid::ui_state::{clamp_delay_ms, clamp_gain_db};

/// Typed state transitions dispatched by `VoxidApp` and `node_editor` handlers (ADR 0158).
#[derive(Debug, Clone, PartialEq)]
pub enum StateAction {
    // Input channel operations
    SetInputEnabled {
        id: String,
        enabled: bool,
    },
    SetInputGainDb {
        id: String,
        gain_db: f32,
    },
    /// Sets input pan in config range `[-1.0, 1.0]`.
    SetInputPan {
        id: String,
        pan: f32,
    },
    SetInputMute {
        id: String,
        muted: bool,
    },
    SetInputSolo {
        id: String,
        solo: InputSoloMode,
    },
    SetInputPhaseInvert {
        id: String,
        phase_invert: bool,
    },
    SetInputDelayMs {
        id: String,
        delay_ms: f32,
    },
    SetInputBypass {
        id: String,
        bypass: bool,
    },
    SetInputChannelMode {
        id: String,
        channel_mode: InputChannelMode,
    },
    SetInputEq {
        id: String,
        eq: ParametricEqConfig,
    },
    /// Replaces `driver_device` (and display name if requested) of an existing input channel (ADR 0197).
    SetInputDriverDevice {
        id: String,
        name: Option<String>,
        driver_device: Option<String>,
    },
    /// Replaces `audio_file.path` of an existing file-source input channel (ADR 0197).
    SetInputAudioFile {
        id: String,
        path: String,
    },
    /// Replaces `asset_path` of an existing SE button (ADR 0197).
    SetSeButtonAudioFile {
        id: String,
        path: String,
    },

    // Output bus operations
    SetBusEnabled {
        id: String,
        enabled: bool,
    },
    SetBusGainDb {
        id: String,
        gain_db: f32,
    },
    SetBusMute {
        id: String,
        muted: bool,
    },
    SetBusMonitor {
        id: String,
        monitor: bool,
    },
    SetBusEq {
        id: String,
        eq: ParametricEqConfig,
    },
    /// Replaces `driver_device` (and display name if requested) of an existing output bus (ADR 0197).
    SetBusDriverDevice {
        id: String,
        name: Option<String>,
        driver_device: Option<String>,
    },

    // Channel group operations
    SetGroupEnabled {
        id: String,
        enabled: bool,
    },
    SetGroupMute {
        id: String,
        muted: bool,
    },
    SetGroupSolo {
        id: String,
        solo: bool,
    },
    SetGroupMonitor {
        id: String,
        monitor: bool,
    },
    SetGroupGainDb {
        id: String,
        gain_db: f32,
    },

    // Audio graph operations
    SetGraph {
        graph: AudioGraphConfig,
    },
    SetGraphNodeEnabled {
        node_id: String,
        enabled: bool,
    },
    SetGraphNodeBypass {
        node_id: String,
        bypass: bool,
    },
    SetGraphNodeParam {
        node_id: String,
        key: String,
        value: toml::Value,
    },
    SetNodeGroupEnabled {
        group_id: String,
        enabled: bool,
    },
    SetNodeGroupBypass {
        group_id: String,
        bypass: bool,
    },

    // Master controls, EQ, howling protection, and sends
    SetMasterBypass {
        bypass: bool,
    },
    SetMasterEq {
        eq: ParametricEqConfig,
    },
    SetHowlingProtectionMode {
        mode: HowlingProtectionMode,
    },
    SetSend {
        input_id: String,
        output_id: String,
        level_db: f32,
        tap: ConfigSendTap,
        enabled: bool,
    },
}

fn map_edit_err(err: EditError) -> EngineError {
    EngineError::InvalidConfig(err.to_string())
}

fn validate_and_normalize(config: VoxidConfig) -> Result<VoxidConfig, EngineError> {
    config
        .validate()
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    Ok(config.normalized())
}

fn clamp_config_pan(pan: f32) -> f32 {
    if !pan.is_finite() {
        0.0
    } else {
        pan.clamp(-1.0, 1.0)
    }
}

/// Runtime audio control state outside [`VoxidConfig`], managed by the pure reducer
/// (root ADR 0178, invariant `I4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionAudioState {
    pub master_bypass: bool,
}

/// Pure reducer producing the next validated & normalized `(VoxidConfig, SessionAudioState)`
/// pair from `(config, session)` and `action` (root ADR 0178, invariant `I4`).
pub fn reduce_with_session(
    config: &VoxidConfig,
    session: &SessionAudioState,
    action: StateAction,
) -> Result<(VoxidConfig, SessionAudioState), EngineError> {
    match action {
        StateAction::SetMasterBypass { bypass } => {
            let next_cfg = validate_and_normalize(config.clone())?;
            Ok((
                next_cfg,
                SessionAudioState {
                    master_bypass: bypass,
                },
            ))
        }
        other => {
            let next_cfg = reduce(config, other)?;
            Ok((next_cfg, *session))
        }
    }
}

/// Pure reducer producing the next validated & normalized [`VoxidConfig`] from `current` and `action` (ADR 0158).
///
/// Enforces ADR 0109 invariants: toggling an input/output device `enabled` also toggles
/// matching `graph.nodes` (`device_id`) `enabled`, and toggling an `Input`/`Output`
/// graph node `enabled` also toggles matching device `enabled` and sibling nodes.
pub fn reduce(current: &VoxidConfig, action: StateAction) -> Result<VoxidConfig, EngineError> {
    match action {
        StateAction::SetInputEnabled { id, enabled } => {
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            dev.enabled = enabled;
            if let Some(ref mut graph) = next.graph {
                for node in &mut graph.nodes {
                    if node.kind == GraphNodeKind::Input
                        && node.device_id.as_deref() == Some(id.as_str())
                    {
                        node.enabled = enabled;
                    }
                }
            }
            validate_and_normalize(next)
        }
        StateAction::SetInputGainDb { id, gain_db } => {
            let clamped = clamp_gain_db(gain_db);
            edit::set_gain(current, Some(DeviceKind::Input), &id, clamped).map_err(map_edit_err)
        }
        StateAction::SetInputPan { id, pan } => {
            let clamped = clamp_config_pan(pan);
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            dev.pan = clamped;
            validate_and_normalize(next)
        }
        StateAction::SetInputMute { id, muted } => {
            edit::set_mute(current, Some(DeviceKind::Input), &id, muted).map_err(map_edit_err)
        }
        StateAction::SetInputSolo { id, solo } => {
            edit::set_input_solo(current, &id, solo).map_err(map_edit_err)
        }
        StateAction::SetInputPhaseInvert { id, phase_invert } => {
            edit::set_input_phase(current, &id, phase_invert).map_err(map_edit_err)
        }
        StateAction::SetInputDelayMs { id, delay_ms } => {
            let clamped = clamp_delay_ms(delay_ms);
            edit::set_input_delay(current, &id, clamped).map_err(map_edit_err)
        }
        StateAction::SetInputBypass { id, bypass } => {
            edit::set_input_bypass(current, &id, bypass).map_err(map_edit_err)
        }
        StateAction::SetInputChannelMode { id, channel_mode } => {
            edit::set_input_channel_mode(current, &id, channel_mode).map_err(map_edit_err)
        }
        StateAction::SetInputEq { id, eq } => {
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            dev.eq = eq.normalized();
            validate_and_normalize(next)
        }
        StateAction::SetInputDriverDevice {
            id,
            name,
            driver_device,
        } => {
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            if let Some(new_name) = name {
                dev.name = new_name;
            }
            dev.driver_device = driver_device;
            dev.enabled = true;
            if let Some(ref mut graph) = next.graph {
                for node in &mut graph.nodes {
                    if node.kind == GraphNodeKind::Input
                        && node.device_id.as_deref() == Some(id.as_str())
                    {
                        node.enabled = true;
                    }
                }
            }
            validate_and_normalize(next)
        }
        StateAction::SetInputAudioFile { id, path } => {
            let mut next = current.clone();
            let Some(dev) = next.inputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            if let Some(ref mut file_cfg) = dev.audio_file {
                file_cfg.path = path;
            } else {
                dev.audio_file = Some(voxid::config::AudioFileSourceConfig {
                    path,
                    auto_play: true,
                });
            }
            validate_and_normalize(next)
        }
        StateAction::SetSeButtonAudioFile { id, path } => {
            let mut next = current.clone();
            let Some(btn) = next.se_buttons.iter_mut().find(|b| b.id == id) else {
                return Err(EngineError::InvalidConfig(format!(
                    "unknown se button `{id}`"
                )));
            };
            btn.asset_path = path;
            validate_and_normalize(next)
        }

        StateAction::SetBusEnabled { id, enabled } => {
            let mut next = current.clone();
            let Some(dev) = next.outputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus `{id}`")));
            };
            dev.enabled = enabled;
            if let Some(ref mut graph) = next.graph {
                for node in &mut graph.nodes {
                    if node.kind == GraphNodeKind::Output
                        && node.device_id.as_deref() == Some(id.as_str())
                    {
                        node.enabled = enabled;
                    }
                }
            }
            validate_and_normalize(next)
        }
        StateAction::SetBusGainDb { id, gain_db } => {
            let clamped = clamp_gain_db(gain_db);
            edit::set_bus_gain(current, &id, clamped).map_err(map_edit_err)
        }
        StateAction::SetBusMute { id, muted } => {
            edit::set_bus_mute(current, &id, muted).map_err(map_edit_err)
        }
        StateAction::SetBusMonitor { id, monitor } => {
            let mut next = current.clone();
            let Some(dev) = next.outputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus `{id}`")));
            };
            dev.monitor = monitor;
            validate_and_normalize(next)
        }
        StateAction::SetBusEq { id, eq } => {
            let mut next = current.clone();
            let Some(dev) = next.outputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus `{id}`")));
            };
            dev.eq = eq.normalized();
            validate_and_normalize(next)
        }
        StateAction::SetBusDriverDevice {
            id,
            name,
            driver_device,
        } => {
            let mut next = current.clone();
            let Some(dev) = next.outputs.iter_mut().find(|d| d.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus `{id}`")));
            };
            if let Some(new_name) = name {
                dev.name = new_name;
            }
            dev.driver_device = driver_device;
            dev.enabled = true;
            if let Some(ref mut graph) = next.graph {
                for node in &mut graph.nodes {
                    if node.kind == GraphNodeKind::Output
                        && node.device_id.as_deref() == Some(id.as_str())
                    {
                        node.enabled = true;
                    }
                }
            }
            validate_and_normalize(next)
        }

        StateAction::SetGroupEnabled { id, enabled } => {
            edit::set_group_enabled(current, &id, enabled).map_err(map_edit_err)
        }
        StateAction::SetGroupMute { id, muted } => {
            let mut next = current.clone();
            let Some(group) = next.groups.iter_mut().find(|g| g.id == id) else {
                return Err(EngineError::InvalidConfig(format!("unknown group `{id}`")));
            };
            group.mute = muted;
            validate_and_normalize(next)
        }
        StateAction::SetGroupSolo { id, solo } => {
            edit::set_group_solo(current, &id, solo).map_err(map_edit_err)
        }
        StateAction::SetGroupMonitor { id, monitor } => {
            edit::set_group_monitor(current, &id, monitor).map_err(map_edit_err)
        }
        StateAction::SetGroupGainDb { id, gain_db } => {
            let clamped = clamp_gain_db(gain_db);
            edit::set_group_gain(current, &id, clamped).map_err(map_edit_err)
        }

        StateAction::SetGraph { graph } => {
            let mut next = current.clone();
            next.graph = Some(graph);
            validate_and_normalize(next)
        }
        StateAction::SetGraphNodeEnabled { node_id, enabled } => {
            edit::set_graph_node_enabled(current, &node_id, enabled).map_err(map_edit_err)
        }
        StateAction::SetGraphNodeBypass { node_id, bypass } => {
            edit::set_graph_node_bypass(current, &node_id, bypass).map_err(map_edit_err)
        }
        StateAction::SetGraphNodeParam {
            node_id,
            key,
            value,
        } => edit::set_graph_node_param(current, &node_id, &key, value).map_err(map_edit_err),
        StateAction::SetNodeGroupEnabled { group_id, enabled } => {
            let mut next = current.clone();
            let Some(ref mut graph) = next.graph else {
                return Err(EngineError::InvalidConfig(
                    "audio graph is not configured".to_string(),
                ));
            };
            let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == group_id) else {
                return Err(EngineError::InvalidConfig(format!(
                    "node group `{group_id}` not found"
                )));
            };
            group.enabled = enabled;
            validate_and_normalize(next)
        }
        StateAction::SetNodeGroupBypass { group_id, bypass } => {
            let mut next = current.clone();
            let Some(ref mut graph) = next.graph else {
                return Err(EngineError::InvalidConfig(
                    "audio graph is not configured".to_string(),
                ));
            };
            let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == group_id) else {
                return Err(EngineError::InvalidConfig(format!(
                    "node group `{group_id}` not found"
                )));
            };
            group.bypass = bypass;
            validate_and_normalize(next)
        }

        StateAction::SetMasterBypass { .. } => validate_and_normalize(current.clone()),
        StateAction::SetMasterEq { eq } => {
            let mut next = current.clone();
            next.master_eq = eq.normalized();
            validate_and_normalize(next)
        }
        StateAction::SetHowlingProtectionMode { mode } => {
            let mut next = current.clone();
            next.howling_guard.mode = mode;
            validate_and_normalize(next)
        }
        StateAction::SetSend {
            input_id,
            output_id,
            level_db,
            tap,
            enabled,
        } => {
            let clamped = clamp_gain_db(level_db);
            let mut next = current.clone();
            if !next.inputs.iter().any(|d| d.id == input_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "unknown input `{input_id}`"
                )));
            }
            if !next.outputs.iter().any(|d| d.id == output_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "unknown bus `{output_id}`"
                )));
            }
            if let Some(existing) = next
                .sends
                .iter_mut()
                .find(|s| s.input_id == input_id && s.output_id == output_id)
            {
                existing.level_db = clamped;
                existing.tap = tap;
                existing.enabled = enabled;
            } else {
                next.sends.push(MixerSend {
                    input_id,
                    output_id,
                    level_db: clamped,
                    tap,
                    enabled,
                });
            }
            validate_and_normalize(next)
        }
    }
}
