//! `graph` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;

impl GuiEngineBridge {
    pub fn switch_snapshot(&mut self, snapshot_id: &str) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.active_snapshot = Some(snapshot_id.to_string());
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if self.config.active_snapshot.as_deref() == Some(snapshot_id)
            && next.normalized() == *self.config
        {
            return Ok(());
        }
        self.apply_structural_config(next)
    }

    /// Replaces `config.graph` atomically, validating and recompiling on success.
    pub fn set_graph(&mut self, graph: AudioGraphConfig) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        for input in &mut next.inputs {
            if let Some(node) = graph.nodes.iter().find(|n| {
                n.kind == voxid::config::GraphNodeKind::Input
                    && n.device_id.as_deref() == Some(input.id.as_str())
            }) {
                input.enabled = node.enabled;
            }
        }
        for output in &mut next.outputs {
            if let Some(node) = graph.nodes.iter().find(|n| {
                n.kind == voxid::config::GraphNodeKind::Output
                    && n.device_id.as_deref() == Some(output.id.as_str())
            }) {
                output.enabled = node.enabled;
            }
        }
        next.graph = Some(graph);
        self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
        self.apply_structural_config(next)
    }

    /// Returns the number of structural graph swaps (`set_graph`) executed by this bridge.
    #[must_use]
    pub const fn structural_graph_swap_count(&self) -> u64 {
        self.structural_graph_swap_count
    }

    pub(super) fn resolve_graph_node_index(&self, node_id: &str) -> Option<usize> {
        if let Some(rt) = &self.runtime {
            return rt.graph_node_index(node_id);
        }
        let graph = self.config.graph.as_ref()?;
        let sorted = graph
            .sorted_node_ids(&self.config.inputs, &self.config.outputs)
            .ok()?;
        sorted.iter().position(|id| id == node_id)
    }

    pub(super) fn resolve_graph_node_group_index(&self, group_id: &str) -> Option<usize> {
        self.runtime
            .as_ref()
            .and_then(|rt| rt.graph_node_group_index(group_id))
            .or_else(|| {
                self.config
                    .graph
                    .as_ref()
                    .and_then(|g| g.node_groups.iter().position(|gr| gr.id == group_id))
            })
    }

    pub(super) fn set_node_group_flag(
        &mut self,
        group_id: &str,
        update: impl FnOnce(&mut voxid::config::NodeGroupConfig),
        make_cmd: impl FnOnce(usize) -> EngineCommand,
    ) -> Result<(), EngineError> {
        let group = self
            .config
            .graph
            .as_mut()
            .and_then(|g| g.node_groups.iter_mut().find(|gr| gr.id == group_id))
            .ok_or_else(|| {
                EngineError::InvalidConfig(format!("node group `{group_id}` not found"))
            })?;
        update(group);
        self.mark_dirty();
        if let Some(group_index) = self.resolve_graph_node_group_index(group_id) {
            self.dispatch_command(make_cmd(group_index))?;
        }
        Ok(())
    }

    /// Updates a node group's `enabled` state with a lightweight audio command (ADR 0155).
    pub fn set_node_group_enabled(
        &mut self,
        group_id: &str,
        enabled: bool,
    ) -> Result<(), EngineError> {
        self.set_node_group_flag(
            group_id,
            |group| group.enabled = enabled,
            |group_index| EngineCommand::SetNodeGroupEnabled {
                group_index,
                enabled,
            },
        )
    }

    /// Updates a node group's `bypass` state with a lightweight audio command (ADR 0155).
    pub fn set_node_group_bypass(
        &mut self,
        group_id: &str,
        bypass: bool,
    ) -> Result<(), EngineError> {
        self.set_node_group_flag(
            group_id,
            |group| group.bypass = bypass,
            |group_index| EngineCommand::SetNodeGroupBypass {
                group_index,
                bypass,
            },
        )
    }

    /// Materializes `config.graph` from legacy `sends` if it is currently `None`.
    pub fn ensure_graph(&mut self) -> Result<(), EngineError> {
        if self.config.graph.is_some() {
            return Ok(());
        }
        let mut next = self.config.clone();
        next.graph = Some(AudioGraphConfig::from_legacy_sends(&next));
        self.apply_structural_config(next)
    }

    /// Adds a node to the audio graph, validating and recompiling on success.
    pub fn add_graph_node(&mut self, node: GraphNodeConfig) -> Result<(), EngineError> {
        let next = edit::add_graph_node(&self.config, node)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Removes a node and its incident edges from the audio graph.
    pub fn remove_graph_node(&mut self, node_id: &str) -> Result<(), EngineError> {
        let next = edit::remove_graph_node(&self.config, node_id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Adds a directed edge to the audio graph, rejecting cycles or invalid ports.
    pub fn add_graph_edge(&mut self, edge: GraphEdgeConfig) -> Result<(), EngineError> {
        let next = edit::add_graph_edge(&self.config, edge)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Removes a directed edge from the audio graph.
    pub fn remove_graph_edge(
        &mut self,
        from: &GraphPortRef,
        to: &GraphPortRef,
    ) -> Result<(), EngineError> {
        let next = edit::remove_graph_edge(&self.config, from, to)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Updates a node's 2D canvas position without recompiling or sending audio commands.
    pub fn move_graph_node(
        &mut self,
        node_id: &str,
        position: NodePosition,
    ) -> Result<(), EngineError> {
        let next = edit::move_graph_node(&self.config, node_id, position)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config.set(next);
        self.mark_dirty();
        Ok(())
    }

    /// グループ座標と所属メンバーノード座標を音声エンジンを止めずにライブ更新する。
    pub fn move_node_group(
        &mut self,
        group_id: &str,
        position: NodePosition,
    ) -> Result<(), EngineError> {
        if !position.x.is_finite() || !position.y.is_finite() {
            return Err(EngineError::InvalidConfig(
                "node group position must be finite".to_string(),
            ));
        }
        let mut next = self.config.clone();
        let Some(graph) = next.graph.as_mut() else {
            return Err(EngineError::InvalidConfig(
                "no audio graph configured".to_string(),
            ));
        };
        let Some(group) = graph.node_groups.iter_mut().find(|g| g.id == group_id) else {
            return Err(EngineError::InvalidConfig(format!(
                "node group `{group_id}` not found"
            )));
        };
        group.position = position;
        let group_cloned = group.clone();
        crate::node_editor::layout_group_members(&group_cloned, &mut graph.nodes);
        self.config.set(next);
        self.mark_dirty();
        Ok(())
    }

    /// 現在のグラフ位置変更を音声エンジンを止めずに検証して保存する。
    pub fn persist_graph_positions(&mut self) -> Result<(), EngineError> {
        let next = self.config.clone();
        self.persist_metadata_only(next)
    }

    /// Updates a graph node's display label without recompiling the audio engine.
    pub fn rename_graph_node(&mut self, node_id: &str, label: &str) -> Result<(), EngineError> {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return Err(EngineError::InvalidConfig(
                "node label cannot be empty".to_string(),
            ));
        }
        let mut next = self.config.clone();
        let Some(graph) = next.graph.as_mut() else {
            return Err(EngineError::InvalidConfig(
                "no audio graph configured".to_string(),
            ));
        };
        let Some(node) = graph.nodes.iter_mut().find(|n| n.id == node_id) else {
            return Err(EngineError::InvalidConfig(format!(
                "graph node `{node_id}` not found"
            )));
        };
        node.label = Some(trimmed.to_string());
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.persist_metadata_only(next)
    }

    /// Updates a graph node's `enabled` state with a lightweight audio command.
    pub fn set_graph_node_enabled(
        &mut self,
        node_id: &str,
        enabled: bool,
    ) -> Result<(), EngineError> {
        let next = edit::set_graph_node_enabled(&self.config, node_id, enabled)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config.set(next);
        self.mark_dirty();

        let target_endpoint = self
            .config
            .graph
            .as_ref()
            .and_then(|g| g.nodes.iter().find(|n| n.id == node_id))
            .and_then(|n| match (n.kind, n.device_id.as_ref()) {
                (
                    voxid::config::GraphNodeKind::Input | voxid::config::GraphNodeKind::Output,
                    Some(dev_id),
                ) => Some((n.kind, dev_id.clone())),
                _ => None,
            });

        let updated_node_ids = match (&self.config.graph, &target_endpoint) {
            (Some(graph), Some((kind, dev_id))) => graph
                .nodes
                .iter()
                .filter(|n| n.kind == *kind && n.device_id.as_deref() == Some(dev_id.as_str()))
                .map(|n| n.id.clone())
                .collect(),
            _ => vec![node_id.to_string()],
        };
        self.dispatch_graph_nodes_enabled(&updated_node_ids, enabled)?;

        if let Some((kind, dev_id)) = target_endpoint {
            match kind {
                voxid::config::GraphNodeKind::Input => {
                    if let Some(idx) = self.config.inputs.iter().position(|d| d.id == dev_id)
                        && let Ok(input_idx) = u32::try_from(idx)
                    {
                        #[cfg(not(target_family = "wasm"))]
                        if let Some(driver) = &mut self.io_driver {
                            let _ = driver.set_input_enabled(idx, enabled);
                        }
                        self.dispatch_command(EngineCommand::SetInputEnabled {
                            id: InputId(input_idx),
                            enabled,
                        })?;
                    }
                }
                voxid::config::GraphNodeKind::Output => {
                    if let Some(idx) = self.config.outputs.iter().position(|d| d.id == dev_id)
                        && let Ok(bus_idx) = u32::try_from(idx)
                    {
                        #[cfg(not(target_family = "wasm"))]
                        if let Some(driver) = &mut self.io_driver {
                            let _ = driver.set_output_enabled(idx, enabled);
                        }
                        let muted = !enabled || self.config.outputs[idx].mute;
                        self.dispatch_command(EngineCommand::SetBusMute {
                            id: EngineBusId(bus_idx),
                            muted,
                        })?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Updates a graph node's `bypass` state with a lightweight audio command.
    pub fn set_graph_node_bypass(
        &mut self,
        node_id: &str,
        bypass: bool,
    ) -> Result<(), EngineError> {
        let next = edit::set_graph_node_bypass(&self.config, node_id, bypass)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config.set(next);
        self.mark_dirty();
        if let Some(node_index) = self.resolve_graph_node_index(node_id) {
            self.dispatch_command(EngineCommand::SetGraphNodeBypass { node_index, bypass })?;
        }
        Ok(())
    }

    /// Updates a graph node parameter with a lightweight audio command when possible.
    pub fn set_graph_node_param(
        &mut self,
        node_id: &str,
        key: &str,
        value: toml::Value,
    ) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        self.ensure_daemon_responds()?;
        let param_key = voxid::engine::GraphNodeParamKey::parse(key);
        let param_val = toml_f32(&value).or_else(|| match (param_key, &value) {
            (
                Some(voxid::engine::GraphNodeParamKey::VoiceTuningMode),
                toml::Value::String(mode_str),
            ) => VoiceTuningMode::parse(mode_str).map(VoiceTuningMode::to_param_f32),
            (
                Some(voxid::engine::GraphNodeParamKey::LatencyMode),
                toml::Value::String(mode_str),
            ) => voxid::config::VoiceConversionLatencyMode::parse(mode_str)
                .map(voxid::config::VoiceConversionLatencyMode::to_param_f32),
            (
                Some(voxid::engine::GraphNodeParamKey::BinauralMode),
                toml::Value::String(mode_str),
            ) => BinauralMode::parse(mode_str).map(BinauralMode::to_param_f32),
            (
                Some(voxid::engine::GraphNodeParamKey::VoiceIsolationPreset),
                toml::Value::String(preset_str),
            ) => voxid::config::VoiceIsolationPreset::parse(preset_str)
                .map(voxid::config::VoiceIsolationPreset::to_param_f32),
            (
                Some(
                    voxid::engine::GraphNodeParamKey::NsEnabled
                    | voxid::engine::GraphNodeParamKey::AecEnabled,
                ),
                toml::Value::Boolean(b),
            ) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        });
        let next = edit::set_graph_node_param(&self.config, node_id, key, value)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let node = next
            .graph
            .as_ref()
            .and_then(|g| g.nodes.iter().find(|n| n.id == node_id))
            .cloned();
        self.config.set(next);
        self.mark_dirty();

        if let Some(node) = node
            && let Some(node_index) = self.resolve_graph_node_index(node_id)
        {
            match node.kind {
                GraphNodeKind::GainPan => {
                    let gain_db = node.params.get("gain_db").and_then(toml_f32).unwrap_or(0.0);
                    let pan = node.params.get("pan").and_then(toml_f32).unwrap_or(0.0);
                    self.dispatch_command(EngineCommand::SetGraphNodeGainPan {
                        node_index,
                        gain_db,
                        pan,
                    })?;
                }
                GraphNodeKind::Delay => {
                    let delay_ms = node
                        .params
                        .get("delay_ms")
                        .and_then(toml_f32)
                        .unwrap_or(0.0);
                    self.dispatch_command(EngineCommand::SetGraphNodeDelayMs {
                        node_index,
                        delay_ms,
                    })?;
                }
                GraphNodeKind::Compressor
                | GraphNodeKind::Limiter
                | GraphNodeKind::NoiseGate
                | GraphNodeKind::Equalizer
                | GraphNodeKind::NoiseSuppressor
                | GraphNodeKind::VoiceConversion
                | GraphNodeKind::VoiceProfile
                | GraphNodeKind::BinauralPanner
                | GraphNodeKind::Reverb
                | GraphNodeKind::VoiceIsolation => {
                    if let (Some(key), Some(value)) = (param_key, param_val) {
                        self.dispatch_command(EngineCommand::SetGraphNodeParam {
                            node_index,
                            key,
                            value,
                        })?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
