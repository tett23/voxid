//! `mixer` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;

/// Converts UI `ChannelMixerState::pan` (`[-1.0, 1.0]`) to config/mixer pan (`[-100.0, 100.0]`).
#[must_use]
pub fn ui_pan_to_config_pan(ui_pan: f32) -> f32 {
    if !ui_pan.is_finite() {
        return 0.0;
    }
    (clamp_pan(ui_pan) * 100.0).clamp(-100.0, 100.0)
}

/// Converts config/mixer pan (`[-100.0, 100.0]`) to UI `ChannelMixerState::pan` (`[-1.0, 1.0]`).
#[must_use]
pub fn config_pan_to_ui_pan(config_pan: f32) -> f32 {
    if !config_pan.is_finite() {
        return 0.0;
    }
    clamp_pan(config_pan / 100.0)
}

/// Generates an unused `(id, display_name)` pair for a new input device against `config`.
#[must_use]
pub fn next_unique_input_id_in(config: &VoxidConfig) -> (String, String) {
    let mut n = config.inputs.len() + 1;
    loop {
        let id = format!("in-{n}");
        if !config.inputs.iter().any(|d| d.id == id) && !config.outputs.iter().any(|d| d.id == id) {
            return (id, format!("Input {n:02}"));
        }
        n += 1;
    }
}

/// Generates an unused `(id, display_name)` pair for a new virtual output device against `config`.
#[must_use]
pub fn next_unique_output_id_in(config: &VoxidConfig) -> (String, String) {
    let mut n = config.outputs.len() + 1;
    loop {
        let id = format!("out-{n}");
        if !config.outputs.iter().any(|d| d.id == id) && !config.inputs.iter().any(|d| d.id == id) {
            return (id, format!("Virtual Out {n:02}"));
        }
        n += 1;
    }
}

/// Generates unused `("Virtual In {n}", "Virtual Out {n}")` display names against `config`.
#[must_use]
pub fn next_unique_virtual_io_pair_names_in(config: &VoxidConfig) -> (String, String) {
    let mut n = 1usize;
    loop {
        let in_name = format!("Virtual In {n}");
        let out_name = format!("Virtual Out {n}");
        if !config.inputs.iter().any(|d| d.name == in_name)
            && !config.outputs.iter().any(|d| d.name == out_name)
        {
            return (in_name, out_name);
        }
        n += 1;
    }
}

impl GuiEngineBridge {
    /// Resolves a UI `ChannelId` back to its persistent config device ID.
    pub fn channel_config_id(&self, cid: ChannelId) -> Option<String> {
        if let Some(bus_idx) = cid.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) {
            self.config
                .outputs
                .get(bus_idx as usize)
                .map(|d| d.id.clone())
        } else {
            self.config.inputs.get(cid.0 as usize).map(|d| d.id.clone())
        }
    }

    /// Resolves a UI `GroupId` back to its persistent config group ID.
    pub fn group_config_id(&self, gid: GroupId) -> Option<String> {
        self.config.groups.get(gid.0 as usize).map(|g| g.id.clone())
    }

    /// Generates an unused `(id, display_name)` pair for a new input device.
    pub fn next_unique_input_id(&self) -> (String, String) {
        next_unique_input_id_in(&self.config)
    }

    /// Generates an unused `(id, display_name)` pair for a new virtual output device.
    pub fn next_unique_output_id(&self) -> (String, String) {
        next_unique_output_id_in(&self.config)
    }

    /// Generates unused `("Virtual In {n}", "Virtual Out {n}")` display names.
    #[must_use]
    pub fn next_unique_virtual_io_pair_names(&self) -> (String, String) {
        next_unique_virtual_io_pair_names_in(&self.config)
    }

    /// Generates an unused `(id, display_name)` pair for a new channel group of the given kind
    /// across both `VoxidConfig::groups` and `graph.node_groups` (root ADR 0196).
    pub fn next_unique_group_id_for_kind(&self, kind: GroupKind) -> (String, String) {
        let id_prefix = voxid::group_sync::group_id_prefix_for_kind(kind);
        let name_prefix = voxid::group_sync::group_name_prefix_for_kind(kind);
        (
            voxid::group_sync::next_unique_group_id(&self.config, id_prefix),
            voxid::group_sync::next_unique_group_name(&self.config, name_prefix),
        )
    }

    /// Generates an unused `(id, display_name)` pair for a new DCA group.
    pub fn next_unique_group_id(&self) -> (String, String) {
        self.next_unique_group_id_for_kind(GroupKind::Dca)
    }

    /// Generates an unused `(queue_id, display_name)` pair for a new SE queue (ADR 0076).
    pub fn next_unique_se_queue_id(&self) -> (String, String) {
        let mut n = self.config.shown().se_queues.len() + 1;
        loop {
            let id = format!("se-queue-{n}");
            if !self.config.shown().se_queues.iter().any(|q| q.id == id)
                && !self.config.inputs.iter().any(|d| d.id == id)
                && !self.config.outputs.iter().any(|d| d.id == id)
            {
                return (id, format!("SE Queue {n}"));
            }
            n += 1;
        }
    }

    /// Generates an unused `SeButtonConfig.id` derived from `base_name` (ADR 0076).
    pub fn next_unique_se_button_id(&self, base_name: &str) -> String {
        let mut slug = String::new();
        let mut last_dash = false;
        for ch in base_name.chars() {
            if ch.is_ascii_alphanumeric() {
                slug.push(ch.to_ascii_lowercase());
                last_dash = false;
            } else if !last_dash && !slug.is_empty() {
                slug.push('-');
                last_dash = true;
            }
        }
        while slug.ends_with('-') {
            slug.pop();
        }
        if slug.is_empty() {
            slug.push_str("pad");
        }
        let base = format!("se-pad-{slug}");
        if !self.config.shown().se_buttons.iter().any(|b| b.id == base) {
            return base;
        }
        let mut n = 2usize;
        loop {
            let candidate = format!("{base}-{n}");
            if !self
                .config
                .shown()
                .se_buttons
                .iter()
                .any(|b| b.id == candidate)
            {
                return candidate;
            }
            n += 1;
        }
    }

    /// Returns existing `SeQueueConfig` entries that are not yet linked to any input or output device (ADR 0076).
    pub fn unlinked_se_queues(&self) -> Vec<SeQueueConfig> {
        self.config
            .shown()
            .se_queues
            .iter()
            .filter(|q| {
                !self.config.inputs.iter().any(|d| d.id == q.id)
                    && !self.config.outputs.iter().any(|d| d.id == q.id)
            })
            .cloned()
            .collect()
    }

    pub fn set_master_bypass(&mut self, bypass: bool) -> Result<(), EngineError> {
        self.dispatch_command(EngineCommand::SetMasterBypass(bypass))
    }

    pub fn set_howling_protection_mode(
        &mut self,
        mode: HowlingProtectionMode,
    ) -> Result<(), EngineError> {
        self.config.howling_guard.mode = mode;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetHowlingProtectionMode(mode))
    }

    pub fn reset_howling_guard(&mut self) -> Result<(), EngineError> {
        self.dispatch_command(EngineCommand::ResetHowlingGuard)?;
        #[cfg(not(target_family = "wasm"))]
        if let Some(status) = self.last_attached_status() {
            self.remember_status(AudioEngineStatus {
                howling_tripped: false,
                current_attenuation_db: 0.0,
                ..status
            });
        }
        Ok(())
    }

    pub(super) fn sync_endpoint_nodes_enabled(
        &mut self,
        kind: voxid::config::GraphNodeKind,
        device_id: &str,
        enabled: bool,
    ) -> Vec<String> {
        let Some(graph) = self.config.graph.as_mut() else {
            return Vec::new();
        };
        let mut updated_ids = Vec::new();
        for node in &mut graph.nodes {
            if node.kind == kind && node.device_id.as_deref() == Some(device_id) {
                node.enabled = enabled;
                updated_ids.push(node.id.clone());
            }
        }
        updated_ids
    }

    pub(super) fn dispatch_graph_nodes_enabled(
        &mut self,
        node_ids: &[String],
        enabled: bool,
    ) -> Result<(), EngineError> {
        let indices: Vec<usize> = node_ids
            .iter()
            .filter_map(|id| self.resolve_graph_node_index(id))
            .collect();
        for node_index in indices {
            self.dispatch_command(EngineCommand::SetGraphNodeEnabled {
                node_index,
                enabled,
            })?;
        }
        Ok(())
    }

    pub fn set_input_enabled(&mut self, id: ChannelId, enabled: bool) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let device_id = {
            let Some(dev) = self.config.inputs.get_mut(idx) else {
                return Err(EngineError::InvalidConfig(format!(
                    "unknown input {}",
                    id.0
                )));
            };
            dev.enabled = enabled;
            dev.id.clone()
        };
        let updated_node_ids = self.sync_endpoint_nodes_enabled(
            voxid::config::GraphNodeKind::Input,
            &device_id,
            enabled,
        );
        self.mark_dirty();
        #[cfg(not(target_family = "wasm"))]
        if let Some(driver) = &mut self.io_driver {
            let _ = driver.set_input_enabled(idx, enabled);
        }
        self.dispatch_command(EngineCommand::SetInputEnabled {
            id: InputId(id.0),
            enabled,
        })?;
        self.dispatch_graph_nodes_enabled(&updated_node_ids, enabled)
    }

    pub fn set_input_mute(&mut self, id: ChannelId, muted: bool) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.mute = muted;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputMute {
            id: InputId(id.0),
            muted,
        })
    }

    pub fn set_input_solo_mode(
        &mut self,
        id: ChannelId,
        solo: InputSoloMode,
    ) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.solo = solo;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputSolo {
            id: InputId(id.0),
            solo: match solo {
                InputSoloMode::Off => SoloMode::Off,
                InputSoloMode::Pfl => SoloMode::Pfl,
                InputSoloMode::Afl => SoloMode::Afl,
            },
        })
    }

    pub fn set_input_gain_db(&mut self, id: ChannelId, gain_db: f32) -> Result<(), EngineError> {
        let clamped = clamp_gain_db(gain_db);
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.gain_db = clamped;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputGainDb {
            id: InputId(id.0),
            gain_db: clamped,
        })
    }

    pub fn set_input_pan(&mut self, id: ChannelId, ui_pan: f32) -> Result<(), EngineError> {
        let cfg_pan = if ui_pan.is_finite() {
            clamp_pan(ui_pan)
        } else {
            0.0
        };
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.pan = cfg_pan;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputPan {
            id: InputId(id.0),
            pan: cfg_pan * 100.0,
        })
    }

    pub fn set_input_delay_ms(&mut self, id: ChannelId, delay_ms: f32) -> Result<(), EngineError> {
        let clamped = clamp_delay_ms(delay_ms);
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.delay_ms = clamped;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputDelayMs {
            id: InputId(id.0),
            delay_ms: clamped,
        })
    }

    pub fn set_input_phase_invert(
        &mut self,
        id: ChannelId,
        phase_invert: bool,
    ) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.phase_invert = phase_invert;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputPhaseInvert {
            id: InputId(id.0),
            phase_invert,
        })
    }

    /// Updates `InputChannelMode` for an input channel, marks dirty for 5s debounced save (ADR 0072),
    /// and dispatches `EngineCommand::SetInputChannelMode` immediately (ADR 0077).
    pub fn set_input_channel_mode(
        &mut self,
        id: ChannelId,
        channel_mode: InputChannelMode,
    ) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        if dev.channel_mode == channel_mode {
            return Ok(());
        }
        dev.channel_mode = channel_mode;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputChannelMode {
            id: InputId(id.0),
            channel_mode,
        })
    }

    /// Updates `mute_system_output` (`CATapMuted`) for a `SystemAudio` input and reapplies
    /// structural audio I/O configuration so the process tap reopens with the new mute behavior
    /// (ADR 0132).
    pub fn set_system_audio_mute_direct(
        &mut self,
        id: ChannelId,
        mute_system_output: bool,
    ) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        if dev.source_kind != InputSourceKind::SystemAudio {
            return Err(EngineError::InvalidConfig(format!(
                "input `{}` is not SystemAudio",
                dev.id
            )));
        }
        if dev.mute_system_output == mute_system_output {
            return Ok(());
        }
        let mut next = self.config.clone();
        next.inputs[idx].mute_system_output = mute_system_output;
        self.apply_structural_config(next)
    }

    pub fn set_input_solo(&mut self, id: ChannelId, solo: bool) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.solo = if solo {
            InputSoloMode::Afl
        } else {
            InputSoloMode::Off
        };
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputSolo {
            id: InputId(id.0),
            solo: if solo { SoloMode::Afl } else { SoloMode::Off },
        })
    }

    pub fn set_input_bypass(&mut self, id: ChannelId, bypass: bool) -> Result<(), EngineError> {
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.bypass = bypass;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetInputBypass {
            id: InputId(id.0),
            bypass,
        })
    }

    pub fn set_input_eq(
        &mut self,
        id: ChannelId,
        eq: voxid::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let norm_eq = eq.normalized();
        let idx = id.0 as usize;
        let Some(dev) = self.config.inputs.get_mut(idx) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                id.0
            )));
        };
        dev.eq = norm_eq.clone();
        self.mark_dirty();
        let snap = voxid::engine::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.dispatch_command(EngineCommand::SetInputEq {
            id: InputId(id.0),
            eq: snap,
        })
    }

    pub fn set_bus_eq(
        &mut self,
        id: ChannelId,
        eq: voxid::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let norm_eq = eq.normalized();
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        dev.eq = norm_eq.clone();
        self.mark_dirty();
        let snap = voxid::engine::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.dispatch_command(EngineCommand::SetBusEq {
            id: EngineBusId(bus_idx),
            eq: snap,
        })
    }

    pub fn set_master_eq(
        &mut self,
        eq: voxid::config::ParametricEqConfig,
    ) -> Result<(), EngineError> {
        let norm_eq = eq.normalized();
        self.config.master_eq = norm_eq.clone();
        self.mark_dirty();
        let snap = voxid::engine::compiled_graph::ParametricEqSnapshot::from_config(&norm_eq);
        self.dispatch_command(EngineCommand::SetMasterEq { eq: snap })
    }

    pub fn set_bus_enabled(&mut self, id: ChannelId, enabled: bool) -> Result<(), EngineError> {
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let (device_id, muted) = {
            let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
            };
            dev.enabled = enabled;
            (dev.id.clone(), !enabled || dev.mute)
        };
        #[cfg(not(target_family = "wasm"))]
        if let Some(driver) = &mut self.io_driver {
            let _ = driver.set_output_enabled(bus_idx as usize, enabled);
        }
        let updated_node_ids = self.sync_endpoint_nodes_enabled(
            voxid::config::GraphNodeKind::Output,
            &device_id,
            enabled,
        );
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetBusMute {
            id: EngineBusId(bus_idx),
            muted,
        })?;
        self.dispatch_graph_nodes_enabled(&updated_node_ids, enabled)
    }

    pub fn set_bus_mute(&mut self, id: ChannelId, muted: bool) -> Result<(), EngineError> {
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let effective_muted = {
            let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
                return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
            };
            dev.mute = muted;
            !dev.enabled || muted
        };
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetBusMute {
            id: EngineBusId(bus_idx),
            muted: effective_muted,
        })
    }

    pub fn set_bus_gain_db(&mut self, id: ChannelId, gain_db: f32) -> Result<(), EngineError> {
        let clamped = clamp_gain_db(gain_db);
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        dev.gain_db = clamped;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetBusGainDb {
            id: EngineBusId(bus_idx),
            gain_db: clamped,
        })
    }

    pub fn set_bus_monitor(&mut self, id: ChannelId, monitor: bool) -> Result<(), EngineError> {
        let Some(bus_idx) = id.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        let Some(dev) = self.config.outputs.get_mut(bus_idx as usize) else {
            return Err(EngineError::InvalidConfig(format!("unknown bus {}", id.0)));
        };
        dev.monitor = monitor;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetBusMonitor {
            id: EngineBusId(bus_idx),
            monitor,
        })
    }

    pub fn set_send(
        &mut self,
        input_id: ChannelId,
        bus_id: BusId,
        level_db: f32,
        mode: PrePostMode,
        enabled: bool,
    ) -> Result<(), EngineError> {
        let clamped = clamp_gain_db(level_db);
        let Some(inp_str) = self
            .config
            .inputs
            .get(input_id.0 as usize)
            .map(|d| d.id.clone())
        else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown input {}",
                input_id.0
            )));
        };
        let Some(out_str) = self
            .config
            .outputs
            .get(bus_id.0 as usize)
            .map(|d| d.id.clone())
        else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown bus {}",
                bus_id.0
            )));
        };
        let cfg_tap = match mode {
            PrePostMode::PreFader => ConfigSendTap::PreFader,
            PrePostMode::PostFader => ConfigSendTap::PostFader,
        };
        if let Some(existing) = self
            .config
            .sends
            .iter_mut()
            .find(|s| s.input_id == inp_str && s.output_id == out_str)
        {
            existing.level_db = clamped;
            existing.tap = cfg_tap;
            existing.enabled = enabled;
        } else {
            self.config.sends.push(MixerSend {
                input_id: inp_str,
                output_id: out_str,
                level_db: clamped,
                tap: cfg_tap,
                enabled,
            });
        }
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetSend {
            input_id: InputId(input_id.0),
            bus_id: EngineBusId(bus_id.0),
            level_db: clamped,
            tap: match mode {
                PrePostMode::PreFader => SendTap::PreFader,
                PrePostMode::PostFader => SendTap::PostFader,
            },
            enabled,
        })
    }

    pub fn set_group_enabled(&mut self, id: GroupId, enabled: bool) -> Result<(), EngineError> {
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown group {}",
                id.0
            )));
        };
        grp.enabled = enabled;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetGroupEnabled {
            id: EngineGroupId(id.0),
            enabled,
        })
    }

    pub fn set_group_solo(&mut self, id: GroupId, solo: bool) -> Result<(), EngineError> {
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown group {}",
                id.0
            )));
        };
        if grp.kind.is_output() {
            return Err(EngineError::InvalidConfig(format!(
                "group `{}` is an output group and does not support solo",
                grp.id
            )));
        }
        grp.solo = solo;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetGroupSolo {
            id: EngineGroupId(id.0),
            solo,
        })
    }

    pub fn set_group_monitor(&mut self, id: GroupId, monitor: bool) -> Result<(), EngineError> {
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown group {}",
                id.0
            )));
        };
        if !grp.kind.is_output() {
            return Err(EngineError::InvalidConfig(format!(
                "group `{}` is not an output group",
                grp.id
            )));
        }
        grp.monitor = monitor;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetGroupMonitor {
            id: EngineGroupId(id.0),
            monitor,
        })
    }

    pub fn set_group_gain_db(&mut self, id: GroupId, gain_db: f32) -> Result<(), EngineError> {
        let clamped = clamp_gain_db(gain_db);
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "unknown group {}",
                id.0
            )));
        };
        grp.gain_db = clamped;
        self.mark_dirty();
        self.dispatch_command(EngineCommand::SetGroupGainDb {
            id: EngineGroupId(id.0),
            gain_db: clamped,
        })
    }

    #[must_use]
    pub fn ducking_rules(&self) -> &[SidechainDuckingConfig] {
        &self.config.ducking
    }

    #[must_use]
    pub fn channel_ducking_target(&self, cid: ChannelId) -> Option<DuckingTarget> {
        if let Some(bus_idx) = cid.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) {
            self.config
                .outputs
                .get(bus_idx as usize)
                .map(|o| DuckingTarget::OutputBus(o.id.clone()))
        } else {
            self.config
                .inputs
                .get(cid.0 as usize)
                .map(|i| DuckingTarget::Input(i.id.clone()))
        }
    }

    #[must_use]
    pub fn ducking_rules_for_channel(&self, cid: ChannelId) -> Vec<SidechainDuckingConfig> {
        let Some(target) = self.channel_ducking_target(cid) else {
            return Vec::new();
        };
        self.config
            .ducking
            .iter()
            .filter(|r| r.target_id == target)
            .cloned()
            .collect()
    }

    #[must_use]
    pub fn eligible_ducking_triggers(&self, cid: ChannelId) -> Vec<(String, String)> {
        let self_input_id = if cid.0 < OUTPUT_CHANNEL_ID_OFFSET {
            self.config
                .inputs
                .get(cid.0 as usize)
                .map(|i| i.id.as_str())
        } else {
            None
        };
        self.config
            .inputs
            .iter()
            .filter(|i| Some(i.id.as_str()) != self_input_id)
            .map(|i| (i.id.clone(), i.name.clone()))
            .collect()
    }

    #[must_use]
    pub fn next_unique_ducking_id(&self, prefix: &str) -> String {
        let mut idx = 1usize;
        loop {
            let candidate = format!("{prefix}-{idx}");
            if !self.config.ducking.iter().any(|r| r.id == candidate) {
                return candidate;
            }
            idx += 1;
        }
    }

    pub fn add_ducking_rule(&mut self, rule: SidechainDuckingConfig) -> Result<(), EngineError> {
        let next = edit::add_ducking_rule(&self.config, rule)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn update_ducking_rule(
        &mut self,
        id: &str,
        update: DuckingRuleUpdate,
    ) -> Result<(), EngineError> {
        let next = edit::set_ducking_rule(&self.config, id, update)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        // `EngineCommand::SetDuckingRule` has no IPC encoding, so the attached daemon
        // receives the rule through the reconciling commit path (root ADR 0226).
        #[cfg(not(target_family = "wasm"))]
        if self.runtime.is_none() && self.mode == RuntimeMode::AttachedClient {
            return self.commit_daemon(next);
        }
        let index = self.resolve_ducking_rule_index(id).or_else(|| {
            next.ducking
                .iter()
                .take(MAX_DUCKING_RULES)
                .position(|r| r.id == id)
        });
        let norm = next.normalized();
        let compiled_rule = index.and_then(|idx| compile_ducking_rules(&norm).into_iter().nth(idx));
        self.config.set(next);
        self.mark_dirty();
        if let (Some(index), Some(rule)) = (index, compiled_rule) {
            self.dispatch_command(EngineCommand::SetDuckingRule { index, rule })?;
        }
        Ok(())
    }

    pub(super) fn resolve_ducking_rule_index(&self, id: &str) -> Option<usize> {
        if let Some(rt) = &self.runtime {
            return rt.ducking_rule_index(id);
        }
        self.config
            .ducking
            .iter()
            .take(MAX_DUCKING_RULES)
            .position(|r| r.id == id)
    }

    pub fn set_ducking_rule_enabled(&mut self, id: &str, enabled: bool) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        self.ensure_daemon_responds()?;
        let next = edit::set_ducking_rule_enabled(&self.config, id, enabled)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let index = self.resolve_ducking_rule_index(id).or_else(|| {
            next.ducking
                .iter()
                .take(MAX_DUCKING_RULES)
                .position(|r| r.id == id)
        });
        self.config.set(next);
        self.mark_dirty();
        if let Some(index) = index {
            self.dispatch_command(EngineCommand::SetDuckingRuleEnabled { index, enabled })?;
        }
        Ok(())
    }

    pub fn remove_ducking_rule(&mut self, id: &str) -> Result<(), EngineError> {
        let next = edit::remove_ducking_rule(&self.config, id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn add_output_device(&mut self, id: &str, name: &str) -> Result<(), EngineError> {
        let next = edit::add_device(&self.config, DeviceKind::Output, id, name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn remove_device(&mut self, id: &str) -> Result<(), EngineError> {
        let next = edit::remove_device(self.config.shown(), None, id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.split_change(next, Self::apply_structural_config)
    }

    pub fn add_group_with_kind(
        &mut self,
        id: &str,
        name: &str,
        kind: GroupKind,
    ) -> Result<(), EngineError> {
        let next = edit::create_group(&self.config, id, name, kind)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    pub fn add_group(&mut self, id: &str, name: &str) -> Result<(), EngineError> {
        self.add_group_with_kind(id, name, GroupKind::Dca)
    }

    pub fn remove_group(&mut self, id: &str) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        let before = next.groups.len();
        next.groups.retain(|g| g.id != id);
        if next.groups.len() == before {
            return Err(EngineError::InvalidConfig(format!("unknown group `{id}`")));
        }
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Renames the device mapped to `cid`, persists `config.toml`, and reloads the engine.
    pub fn rename_device(&mut self, cid: ChannelId, new_name: &str) -> Result<(), EngineError> {
        let id = self
            .channel_config_id(cid)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown channel `{}`", cid.0)))?;
        let kind = if cid.0 >= OUTPUT_CHANNEL_ID_OFFSET {
            DeviceKind::Output
        } else {
            DeviceKind::Input
        };
        let next = edit::rename_device(&self.config, Some(kind), &id, new_name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Renames the group mapped to `gid`, persists `config.toml`, and reloads the engine.
    pub fn rename_group(&mut self, gid: GroupId, new_name: &str) -> Result<(), EngineError> {
        let id = self
            .group_config_id(gid)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown group `{}`", gid.0)))?;
        let next = edit::rename_group(&self.config, &id, new_name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Assigns the channel mapped to `cid` to `gid` (or unassigns when `None`),
    /// persists `config.toml`, and reloads the engine.
    pub fn assign_device_group(
        &mut self,
        cid: ChannelId,
        gid: Option<GroupId>,
    ) -> Result<(), EngineError> {
        let device_id = self
            .channel_config_id(cid)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown channel `{}`", cid.0)))?;
        let kind = if cid.0 >= OUTPUT_CHANNEL_ID_OFFSET {
            DeviceKind::Output
        } else {
            DeviceKind::Input
        };
        let group_id =
            match gid {
                Some(g) => Some(self.group_config_id(g).ok_or_else(|| {
                    EngineError::InvalidConfig(format!("unknown group `{}`", g.0))
                })?),
                None => None,
            };
        let next =
            edit::assign_device_group(&self.config, Some(kind), &device_id, group_id.as_deref())
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Reorders an input or output channel's UI display order and optionally updates its
    /// group membership without altering canonical `ChannelId` / `InputId` / `BusId` mappings
    /// (ADR 0078, ADR 0099).
    pub fn reorder_channel(
        &mut self,
        cid: ChannelId,
        placement: ReorderPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> Result<ReorderChannelOutcome, EngineError> {
        let is_output = cid.0 >= OUTPUT_CHANNEL_ID_OFFSET;
        let direction = if is_output {
            DeviceKind::Output
        } else {
            DeviceKind::Input
        };
        let source_id = self
            .channel_config_id(cid)
            .ok_or_else(|| EngineError::InvalidConfig(format!("unknown channel `{}`", cid.0)))?;
        let resolve_anchor = |anchor_cid: ChannelId| -> Result<String, EngineError> {
            if (anchor_cid.0 >= OUTPUT_CHANNEL_ID_OFFSET) != is_output {
                return Err(EngineError::InvalidConfig(format!(
                    "cannot anchor reorder on channel `{}` from opposite direction",
                    anchor_cid.0
                )));
            }
            self.channel_config_id(anchor_cid).ok_or_else(|| {
                EngineError::InvalidConfig(format!("unknown channel `{}`", anchor_cid.0))
            })
        };
        let target = match placement {
            ReorderPlacement::Top => ChannelReorderTarget::Top,
            ReorderPlacement::Bottom => ChannelReorderTarget::Bottom,
            ReorderPlacement::Before(anchor_cid) => {
                ChannelReorderTarget::Before(resolve_anchor(anchor_cid)?)
            }
            ReorderPlacement::After(anchor_cid) => {
                ChannelReorderTarget::After(resolve_anchor(anchor_cid)?)
            }
        };
        let target_group_id: Option<Option<String>> = match target_group {
            None => None,
            Some(None) => Some(None),
            Some(Some(gid)) => Some(Some(self.group_config_id(gid).ok_or_else(|| {
                EngineError::InvalidConfig(format!("unknown group `{}`", gid.0))
            })?)),
        };

        let next = edit::reorder_channel_and_group(
            &self.config,
            direction,
            &source_id,
            &target,
            target_group_id.as_ref().map(|o| o.as_deref()),
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        let order_changed = match direction {
            DeviceKind::Input => {
                self.config.effective_input_order() != next.effective_input_order()
            }
            DeviceKind::Output => {
                self.config.effective_output_order() != next.effective_output_order()
            }
        };
        let group_changed = self.config.groups != next.groups;
        if !order_changed && !group_changed {
            return Ok(ReorderChannelOutcome {
                changed: false,
                group_changed: false,
            });
        }

        if group_changed {
            self.apply_structural_config(next)?;
        } else {
            self.config.set(next.normalized());
            self.mark_dirty();
        }

        Ok(ReorderChannelOutcome {
            changed: true,
            group_changed,
        })
    }

    /// Reorders an input channel's UI display order and optionally updates its group
    /// membership without altering canonical `ChannelId` / `InputId` mappings (ADR 0078).
    pub fn reorder_input_channel(
        &mut self,
        cid: ChannelId,
        placement: ShellInputPlacement,
        target_group: Option<Option<GroupId>>,
    ) -> Result<ReorderInputOutcome, EngineError> {
        if cid.0 >= OUTPUT_CHANNEL_ID_OFFSET {
            return Err(EngineError::InvalidConfig(format!(
                "cannot reorder output channel `{}`",
                cid.0
            )));
        }
        self.reorder_channel(cid, placement, target_group)
    }
}
