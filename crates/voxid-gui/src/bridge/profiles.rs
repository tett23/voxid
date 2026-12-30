//! `profiles` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;
#[cfg(not(target_family = "wasm"))]
use voxid::player::{config::DeckSet, edit::ProfileOp};

pub(super) fn toml_f32(val: &toml::Value) -> Option<f32> {
    match val {
        toml::Value::Float(f) if f.is_finite() => Some(*f as f32),
        toml::Value::Integer(i) => Some(*i as f32),
        _ => None,
    }
}

pub(super) fn approx_eq_f32(actual: Option<f32>, expected: f32) -> bool {
    actual.is_some_and(|v| (v - expected).abs() <= 1e-5)
}

pub(super) fn node_voice_tuning_mode(node: &GraphNodeConfig) -> Option<VoiceTuningMode> {
    match node.params.get("voice_tuning_mode")? {
        toml::Value::String(s) => VoiceTuningMode::parse(s),
        val => toml_f32(val).map(VoiceTuningMode::from_param_f32),
    }
}

pub(super) fn voice_conversion_node_matches_profile(
    node: &GraphNodeConfig,
    profile: &VoiceProfileConfig,
) -> bool {
    node_voice_tuning_mode(node) == Some(profile.mode)
        && approx_eq_f32(
            node.params.get("pitch_semitones").and_then(toml_f32),
            profile.params.pitch_semitones,
        )
        && approx_eq_f32(
            node.params.get("formant_shift_st").and_then(toml_f32),
            profile.params.formant_shift_st,
        )
        && approx_eq_f32(
            node.params.get("stereo_width_pct").and_then(toml_f32),
            profile.params.stereo_width_pct,
        )
        && approx_eq_f32(
            node.params.get("mix_pct").and_then(toml_f32),
            profile.params.mix_pct,
        )
        && approx_eq_f32(
            Some(
                node.params
                    .get("breathiness_pct")
                    .and_then(toml_f32)
                    .unwrap_or(0.0),
            ),
            profile.params.breathiness_pct,
        )
        && approx_eq_f32(
            Some(
                node.params
                    .get("spectral_tilt_db")
                    .and_then(toml_f32)
                    .unwrap_or(0.0),
            ),
            profile.params.spectral_tilt_db,
        )
        && profile
            .target_f0_hz
            .is_none_or(|t| approx_eq_f32(node.params.get("target_f0_hz").and_then(toml_f32), t))
        && profile.baseline.is_none_or(|b| {
            approx_eq_f32(
                node.params.get("baseline_f0_hz").and_then(toml_f32),
                b.f0_median_hz,
            )
        })
}

/// What the file of `cached` says now, or `cached` when the file is gone (root ADR 0247).
#[cfg(not(target_family = "wasm"))]
fn current_profile(
    lock: &vfs::ConfigLock,
    cached: VoiceProfileConfig,
) -> Result<VoiceProfileConfig, EngineError> {
    match lock.load_profile(&cached.id) {
        Err(vfs::FsError::ProfileNotFound { .. }) => Ok(cached),
        result => result.map_err(|e| EngineError::InvalidConfig(e.to_string())),
    }
}

impl GuiEngineBridge {
    /// Returns cached voice conversion profiles.
    #[must_use]
    pub fn profiles(&self) -> &[VoiceProfileConfig] {
        &self.profiles
    }

    /// Returns the active voice conversion profile id, if any.
    #[must_use]
    pub fn active_profile_id(&self) -> Option<&str> {
        self.config.active_profile.as_deref()
    }

    /// Reloads `profiles/*.toml` from disk on native targets.
    pub fn refresh_profiles(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        {
            if let Ok(list) = vfs::list_profiles(&self.config_path) {
                self.profiles = list;
            }
        }
    }

    /// Creates a new plain-text voice profile (`profiles/<id>.toml`) and caches it.
    pub fn create_profile(
        &mut self,
        id: &str,
        name: Option<&str>,
        mode: VoiceTuningMode,
    ) -> Result<VoiceProfileConfig, EngineError> {
        if self.profiles.iter().any(|p| p.id == id) {
            return Err(EngineError::InvalidConfig(format!(
                "voice profile `{id}` already exists"
            )));
        }
        let profile = edit::create_voice_profile(id, name, mode)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        {
            let lock = self.lock_config()?;
            if vfs::profile_path(&self.config_path, id)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?
                .exists()
            {
                return Err(EngineError::InvalidConfig(format!(
                    "voice profile `{id}` already exists"
                )));
            }
            lock.save_profile(&profile)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        self.profiles.push(profile.clone());
        self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(profile)
    }

    /// Creates `profiles/<preset.id>.toml` if absent without overwriting an existing profile (ADR 0069).
    pub fn ensure_preset_profile(
        &mut self,
        preset: BuiltInVoicePreset,
    ) -> Result<VoiceProfileConfig, EngineError> {
        let id = preset.id();
        if let Some(existing) = self.profiles.iter().find(|p| p.id == id).cloned() {
            return Ok(existing);
        }
        let created = edit::create_voice_profile_from_preset(preset, None, None)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(target_family = "wasm")]
        let profile = created;
        #[cfg(not(target_family = "wasm"))]
        let profile = {
            let lock = self.lock_config()?;
            match lock.load_profile(id) {
                Err(vfs::FsError::ProfileNotFound { .. }) => {
                    lock.save_profile(&created).map(|()| created)
                }
                existing => existing,
            }
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?
        };
        self.profiles.push(profile.clone());
        self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(profile)
    }

    /// Ensures the built-in preset exists and switches `active_profile` to it (ADR 0069).
    pub fn activate_preset_profile(
        &mut self,
        preset: BuiltInVoicePreset,
    ) -> Result<VoiceProfileConfig, EngineError> {
        let _ = self.ensure_preset_profile(preset)?;
        self.switch_profile(preset.id())
    }

    /// Duplicates an existing voice profile to `new_id`.
    pub fn duplicate_profile(
        &mut self,
        source_id: &str,
        new_id: &str,
        new_name: Option<&str>,
    ) -> Result<VoiceProfileConfig, EngineError> {
        let source = self
            .profiles
            .iter()
            .find(|p| p.id == source_id)
            .cloned()
            .ok_or_else(|| {
                EngineError::InvalidConfig(format!("voice profile `{source_id}` not found"))
            })?;
        #[cfg(not(target_family = "wasm"))]
        let lock = self.lock_config()?;
        #[cfg(not(target_family = "wasm"))]
        let source = current_profile(&lock, source)?;
        let mut cloned = edit::create_voice_profile(new_id, new_name, source.mode)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        cloned.description = source.description;
        cloned.params = source.params;
        cloned.target_f0_hz = source.target_f0_hz;
        cloned.baseline = source.baseline;
        cloned.stages = source.stages;
        cloned
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        {
            lock.ensure_new_profile(new_id)
                .and_then(|()| lock.save_profile(&cloned))
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        self.profiles.push(cloned.clone());
        self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(cloned)
    }

    /// Renames an existing voice profile.
    pub fn rename_profile(
        &mut self,
        id: &str,
        new_name: &str,
    ) -> Result<VoiceProfileConfig, EngineError> {
        let current = self
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| EngineError::InvalidConfig(format!("voice profile `{id}` not found")))?;
        self.change_profile(current, |p| edit::rename_voice_profile(p, new_name))
    }

    /// Applies `edit_fn` to the file of `cached`, or to `cached` when the file is gone, and saves
    /// the result (root ADR 0247).
    fn change_profile(
        &mut self,
        cached: VoiceProfileConfig,
        edit_fn: impl FnOnce(&VoiceProfileConfig) -> Result<VoiceProfileConfig, edit::EditError>,
    ) -> Result<VoiceProfileConfig, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        let lock = self.lock_config()?;
        #[cfg(not(target_family = "wasm"))]
        let cached = current_profile(&lock, cached)?;
        let updated = edit_fn(&cached).map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        lock.save_profile(&updated)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(slot) = self.profiles.iter_mut().find(|p| p.id == updated.id) {
            *slot = updated.clone();
        }
        Ok(updated)
    }

    /// Deletes an inactive voice profile.
    pub fn delete_profile(&mut self, id: &str) -> Result<(), EngineError> {
        if self.config.active_profile.as_deref() == Some(id) {
            return Err(EngineError::InvalidConfig(format!(
                "cannot delete active voice profile `{id}`"
            )));
        }
        #[cfg(not(target_family = "wasm"))]
        {
            self.lock_config()?
                .delete_profile(id, &self.config)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        self.profiles.retain(|p| p.id != id);
        Ok(())
    }

    /// Switches `VoxidConfig::active_profile` to `id` and applies its parameters to
    /// `VoiceConversion` nodes via live parameter commands without restarting audio I/O (ADR 0059).
    pub fn switch_profile(&mut self, id: &str) -> Result<VoiceProfileConfig, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        let profile = vfs::load_profile(&self.config_path, id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(target_family = "wasm")]
        let profile = self
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| EngineError::InvalidConfig(format!("voice profile `{id}` not found")))?;

        let already_active_and_synced = self.config.active_profile.as_deref() == Some(id)
            && self.config.graph.as_ref().is_none_or(|g| {
                g.nodes
                    .iter()
                    .filter(|n| n.kind == GraphNodeKind::VoiceConversion)
                    .all(|n| voice_conversion_node_matches_profile(n, &profile))
            });
        if already_active_and_synced {
            return Ok(profile);
        }

        #[cfg(not(target_family = "wasm"))]
        self.ensure_daemon_responds()?;
        let next = edit::apply_voice_profile_to_config(&self.config, &profile)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config.set(next.normalized());

        let vc_node_ids: Vec<String> = self
            .config
            .graph
            .as_ref()
            .map(|g| {
                g.nodes
                    .iter()
                    .filter(|n| n.kind == GraphNodeKind::VoiceConversion)
                    .map(|n| n.id.clone())
                    .collect()
            })
            .unwrap_or_default();

        for node_id in vc_node_ids {
            if let Some(node_index) = self.resolve_graph_node_index(&node_id) {
                self.dispatch_voice_profile_params(node_index, &profile)?;
            }
        }

        if let Some(slot) = self.profiles.iter_mut().find(|p| p.id == id) {
            *slot = profile.clone();
        } else {
            self.profiles.push(profile.clone());
            self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        self.mark_dirty();
        Ok(profile)
    }

    /// Returns the cached configuration profiles (`config-profiles/*.toml`, ADR 0167).
    #[must_use]
    pub fn config_profiles(&self) -> &[ConfigProfile] {
        &self.config_profiles
    }

    /// Returns the active configuration profile ID, if any (`None` = inline mode).
    #[must_use]
    pub fn active_config_profile_id(&self) -> Option<&str> {
        self.config.active_config_profile.as_deref()
    }

    /// Returns the display label for the active configuration profile (`(inline)` when unset).
    #[must_use]
    pub fn active_config_profile_label(&self) -> String {
        match self.config.active_config_profile.as_deref() {
            Some(id) => self
                .config_profiles
                .iter()
                .find(|p| p.id == id)
                .map_or_else(|| id.to_string(), |p| p.name.clone()),
            None => "(inline)".to_string(),
        }
    }

    /// Reloads `config-profiles/*.toml` from disk (no-op on wasm32).
    pub fn refresh_config_profiles(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        if let Ok(list) = vfs::list_config_profiles(&self.config_path) {
            self.config_profiles = list;
        }
    }

    /// Saves the current audio configuration section back into the active `config-profiles/<id>.toml`.
    pub fn save_active_config_profile(&mut self) -> Result<ConfigProfile, EngineError> {
        let Some(id) = self.config.active_config_profile.clone() else {
            return Err(EngineError::InvalidConfig(
                "no active configuration profile; use Save As".to_string(),
            ));
        };
        #[cfg(not(target_family = "wasm"))]
        let (name, description, include_audio) = {
            let existing = vfs::load_config_profile(&self.config_path, &id)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            (
                existing.name,
                existing.description,
                existing.audio.is_some(),
            )
        };
        #[cfg(target_family = "wasm")]
        let (name, description, include_audio) = {
            let existing = self
                .config_profiles
                .iter()
                .find(|p| p.id == id)
                .ok_or_else(|| {
                    EngineError::InvalidConfig(format!("configuration profile `{id}` not found"))
                })?;
            (
                existing.name.clone(),
                existing.description.clone(),
                existing.audio.is_some(),
            )
        };
        self.save_config_profile_as(&id, &name, description, include_audio, false, true)
    }

    /// Saves the current audio configuration section as `config-profiles/<id>.toml` (ADR 0167).
    pub fn save_config_profile_as(
        &mut self,
        id: &str,
        name: &str,
        description: Option<String>,
        include_audio: bool,
        activate: bool,
        force: bool,
    ) -> Result<ConfigProfile, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        self.ensure_not_loading()?;
        let profile =
            ConfigProfile::from_config(id, name, description, include_audio, &self.config);
        profile
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        {
            vfs::save_config_profile_with_overwrite(&self.lock_config()?, &profile, force)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            let active = self.config.active_config_profile.clone();
            self.change_profile_items(active.as_deref(), id, ProfileOp::Save);
        }
        #[cfg(target_family = "wasm")]
        {
            if !force && self.config_profiles.iter().any(|p| p.id == id) {
                return Err(EngineError::InvalidConfig(format!(
                    "configuration profile `{id}` already exists"
                )));
            }
        }
        if let Some(slot) = self.config_profiles.iter_mut().find(|p| p.id == id) {
            *slot = profile.clone();
        } else {
            self.config_profiles.push(profile.clone());
            self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        if activate {
            let mut next = self.config.clone();
            next.active_config_profile = Some(id.to_string());
            #[cfg(not(target_family = "wasm"))]
            self.save_config_and_record(&next)?;
            self.config.set(next.normalized());
        }
        Ok(profile)
    }

    /// Saves the audio section of an arbitrary validated `candidate` configuration as
    /// `config-profiles/<id>.toml` without copying machine-local settings (ADR 0167/0170).
    pub fn save_config_profile_from_config(
        &mut self,
        id: &str,
        name: &str,
        description: Option<String>,
        candidate: &VoxidConfig,
        force: bool,
    ) -> Result<ConfigProfile, EngineError> {
        let profile = ConfigProfile::from_config(id, name, description, false, candidate);
        profile
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        let profile = {
            let decks = DeckSet::from_config_profile(&profile);
            let profile = DeckSet::default().put_into(profile);
            vfs::save_config_profile_with_overwrite(&self.lock_config()?, &profile, force)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            self.set_profile_items(id, &decks);
            profile
        };
        #[cfg(target_family = "wasm")]
        {
            if !force && self.config_profiles.iter().any(|p| p.id == id) {
                return Err(EngineError::InvalidConfig(format!(
                    "configuration profile `{id}` already exists"
                )));
            }
        }
        if let Some(slot) = self.config_profiles.iter_mut().find(|p| p.id == id) {
            *slot = profile.clone();
        } else {
            self.config_profiles.push(profile.clone());
            self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        Ok(profile)
    }

    /// Saves an embedded voice profile only when no local profile with the same `id` exists (ADR 0170).
    pub fn save_embedded_voice_profile_if_missing(
        &mut self,
        profile: &VoiceProfileConfig,
    ) -> Result<bool, EngineError> {
        if self.profiles.iter().any(|p| p.id == profile.id) {
            return Ok(false);
        }
        profile
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(not(target_family = "wasm"))]
        {
            let lock = self.lock_config()?;
            match lock
                .ensure_new_profile(&profile.id)
                .and_then(|()| lock.save_profile(profile))
            {
                Ok(()) => {}
                Err(vfs::FsError::ProfileAlreadyExists { .. }) => return Ok(false),
                Err(err) => return Err(EngineError::InvalidConfig(err.to_string())),
            }
        }
        self.profiles.push(profile.clone());
        self.profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(true)
    }

    /// Switches to `config-profiles/<id>.toml` atomically via `EngineReconciler::diff_with_crossfade`
    /// while preserving machine-local settings. Rolls back completely on any failure (ADR 0167).
    pub fn switch_config_profile(
        &mut self,
        id: &str,
        crossfade_ms: Option<f32>,
    ) -> Result<voxid::engine::ReconcilePlan, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        let profile = vfs::load_config_profile(&self.config_path, id)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        #[cfg(target_family = "wasm")]
        let profile = self
            .config_profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| {
                EngineError::InvalidConfig(format!("configuration profile `{id}` not found"))
            })?;

        #[cfg(not(target_family = "wasm"))]
        self.ensure_daemon_responds()?;
        #[cfg(not(target_family = "wasm"))]
        self.ensure_not_loading()?;
        let prev_config = self.config.clone();
        let mut candidate = voxid::config::merge_config_profile(&prev_config, &profile);
        candidate.active_config_profile = Some(id.to_string());
        candidate
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        #[cfg(not(target_family = "wasm"))]
        let prev_swap_count = self.structural_graph_swap_count;
        let plan = if let Some(rt) = self.runtime.as_mut() {
            #[cfg(not(target_family = "wasm"))]
            let p = commit_config_on_runtime_with_crossfade(
                rt,
                candidate.clone(),
                self.io_driver.as_mut(),
                crossfade_ms,
            )?;
            #[cfg(target_family = "wasm")]
            let p = commit_config_on_runtime_with_crossfade(rt, candidate.clone(), crossfade_ms)?;
            if matches!(p, voxid::engine::ReconcilePlan::Structural { .. }) {
                self.structural_graph_swap_count = self.structural_graph_swap_count.wrapping_add(1);
            }
            p
        } else {
            voxid::engine::EngineReconciler::diff_with_crossfade(
                &prev_config,
                &candidate,
                crossfade_ms,
            )?
        };

        let norm = self
            .runtime
            .as_ref()
            .map_or_else(|| candidate.normalized(), |rt| rt.config().clone());
        #[cfg(not(target_family = "wasm"))]
        let saved = self
            .lock_config()
            .map_err(EngineError::from)
            .and_then(|lock| {
                let plan = self.plan_save(&norm)?;
                write_save_plan(
                    &lock,
                    plan,
                    &mut self.last_written_toml,
                    &mut self.config_save_count,
                )
            });
        #[cfg(not(target_family = "wasm"))]
        match saved {
            Ok(saved) => {
                self.finish_save(&saved);
                if self.mode == RuntimeMode::AttachedClient {
                    // A daemon that does not run reads the file when it starts.
                    let _ = self.commit_saved_config(saved.config);
                }
            }
            Err(err) => {
                if let Some(rt) = self.runtime.as_mut() {
                    let _ = commit_config_on_runtime_with_crossfade(
                        rt,
                        prev_config,
                        self.io_driver.as_mut(),
                        crossfade_ms,
                    );
                }
                self.structural_graph_swap_count = prev_swap_count;
                return Err(err);
            }
        }
        self.config.set(norm);
        self.refresh_config_profiles();
        Ok(plan)
    }

    /// Duplicates `source_id` to `target_id` without switching the active configuration profile.
    pub fn duplicate_config_profile(
        &mut self,
        source_id: &str,
        target_id: &str,
        new_name: Option<&str>,
        force: bool,
    ) -> Result<ConfigProfile, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        let dup = {
            let dup = vfs::duplicate_config_profile(
                &self.lock_config()?,
                source_id,
                target_id,
                new_name,
                force,
            )
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            let from = source_id.to_string();
            self.change_profile_items(None, target_id, ProfileOp::CopyOf { from });
            dup
        };
        #[cfg(target_family = "wasm")]
        let dup = {
            if !voxid::config::is_valid_config_profile_id(target_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "invalid configuration profile id `{target_id}`"
                )));
            }
            if !force && self.config_profiles.iter().any(|p| p.id == target_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "configuration profile `{target_id}` already exists"
                )));
            }
            let mut src = self
                .config_profiles
                .iter()
                .find(|p| p.id == source_id)
                .cloned()
                .ok_or_else(|| {
                    EngineError::InvalidConfig(format!(
                        "configuration profile `{source_id}` not found"
                    ))
                })?;
            src.id = target_id.to_string();
            if let Some(name) = new_name {
                src.name = name.to_string();
            }
            src.validate()
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            src
        };
        if let Some(slot) = self.config_profiles.iter_mut().find(|p| p.id == dup.id) {
            *slot = dup.clone();
        } else {
            self.config_profiles.push(dup.clone());
            self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        Ok(dup)
    }

    /// Renames `old_id` to `new_id`, updating `active_config_profile` and OBS scene bindings.
    pub fn rename_config_profile(
        &mut self,
        old_id: &str,
        new_id: &str,
        new_name: Option<&str>,
    ) -> Result<ConfigProfile, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        self.ensure_not_loading()?;
        #[cfg(not(target_family = "wasm"))]
        let (renamed, updated_cfg, file_was_own) = {
            let lock = self.lock_config()?;
            let file_was_own =
                std::fs::read_to_string(&self.config_path).ok() == self.last_written_toml;
            let (renamed, updated_cfg) =
                vfs::rename_config_profile(&lock, old_id, new_id, new_name)
                    .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            (renamed, updated_cfg, file_was_own)
        };
        #[cfg(not(target_family = "wasm"))]
        if new_id != old_id {
            // A copy also replaces what another program may have taken in for the new id meanwhile.
            let from = old_id.to_string();
            self.change_profile_items(None, new_id, ProfileOp::CopyOf { from });
            self.change_profile_items(None, old_id, ProfileOp::Remove);
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(cfg) = updated_cfg {
            // The next save must not take the new id for an external change (root ADR 0241).
            if file_was_own && let Ok(text) = cfg.to_toml_string() {
                self.last_written_toml = Some(text);
            }
            self.config.set(cfg.normalized());
            if let Some(rt) = self.runtime.as_mut() {
                rt.sync_config(self.config.clone());
            }
        }
        #[cfg(target_family = "wasm")]
        let renamed = {
            if !voxid::config::is_valid_config_profile_id(new_id) {
                return Err(EngineError::InvalidConfig(format!(
                    "invalid configuration profile id `{new_id}`"
                )));
            }
            let Some(pos) = self.config_profiles.iter().position(|p| p.id == old_id) else {
                return Err(EngineError::InvalidConfig(format!(
                    "configuration profile `{old_id}` not found"
                )));
            };
            let mut p = self.config_profiles[pos].clone();
            p.id = new_id.to_string();
            if let Some(name) = new_name {
                p.name = name.to_string();
            }
            p.validate()
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            if self.config.active_config_profile.as_deref() == Some(old_id) {
                self.config.active_config_profile = Some(new_id.to_string());
            }
            for b in &mut self.config.obs_websocket.scene_bindings {
                if b.config_profile_id.as_deref() == Some(old_id) {
                    b.config_profile_id = Some(new_id.to_string());
                }
            }
            p
        };
        self.config_profiles
            .retain(|p| p.id != old_id && p.id != new_id);
        self.config_profiles.push(renamed.clone());
        self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(renamed)
    }

    /// Deletes a configuration profile, rejecting the active one unless `fallback_inline` is `true`.
    pub fn delete_config_profile(
        &mut self,
        id: &str,
        fallback_inline: bool,
    ) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        self.ensure_not_loading()?;
        #[cfg(not(target_family = "wasm"))]
        if fallback_inline && self.config.active_config_profile.as_deref() == Some(id) {
            self.delete_active_config_profile(id)?;
            self.change_profile_items(Some(id), id, ProfileOp::Remove);
        } else {
            vfs::delete_config_profile(&self.lock_config()?, id, &self.config, false)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            self.change_profile_items(None, id, ProfileOp::Remove);
        }
        #[cfg(target_family = "wasm")]
        {
            if self.config.active_config_profile.as_deref() == Some(id) {
                if !fallback_inline {
                    return Err(EngineError::InvalidConfig(format!(
                        "cannot delete active configuration profile `{id}`"
                    )));
                }
                self.config.active_config_profile = None;
            }
        }
        self.config_profiles.retain(|p| p.id != id);
        Ok(())
    }

    /// Leaves the active profile, keeping external changes of `config.toml` (root ADR 0247), and
    /// deletes its file under the same lock.
    #[cfg(not(target_family = "wasm"))]
    fn delete_active_config_profile(&mut self, id: &str) -> Result<(), EngineError> {
        let fs_error = |e: vfs::FsError| EngineError::InvalidConfig(e.to_string());
        let path = vfs::config_profile_path(&self.config_path, id).map_err(fs_error)?;
        let mut next = self.config.clone();
        next.active_config_profile = None;
        let next = next.normalized();

        let lock = self.lock_config()?;
        if !path.exists() {
            let id = id.to_string();
            return Err(fs_error(vfs::FsError::ConfigProfileNotFound { id, path }));
        }
        let plan = self.plan_save(&next)?;
        let saved = write_save_plan(
            &lock,
            plan,
            &mut self.last_written_toml,
            &mut self.config_save_count,
        )?;
        // Edits stay pending, because the daemon has not got them yet.
        self.config.set(next);
        self.sync_runtime_config();
        self.finish_save(&saved);
        vfs::delete_config_profile(&lock, id, &saved.config, false).map_err(fs_error)?;
        Ok(())
    }

    /// Exports a validated configuration profile to `output_path`.
    #[cfg(not(target_family = "wasm"))]
    pub fn export_config_profile(
        &mut self,
        id: &str,
        output_path: &Path,
    ) -> Result<ConfigProfile, EngineError> {
        vfs::export_config_profile(&self.config_path, id, output_path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))
    }

    /// Imports an external TOML configuration profile without modifying `config.toml`.
    #[cfg(not(target_family = "wasm"))]
    pub fn import_config_profile(
        &mut self,
        input_path: &Path,
        id_override: Option<&str>,
        name_override: Option<&str>,
        force: bool,
    ) -> Result<ConfigProfile, EngineError> {
        // It may replace a profile whose items have not moved yet (root ADR 0262).
        drop(self.lock_config()?);
        let imported = vfs::import_config_profile(
            &self.config_path,
            SAVE_LOCK_WAIT,
            input_path,
            id_override,
            name_override,
            force,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(slot) = self
            .config_profiles
            .iter_mut()
            .find(|p| p.id == imported.id)
        {
            *slot = imported.clone();
        } else {
            self.config_profiles.push(imported.clone());
            self.config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
        #[cfg(not(target_family = "wasm"))]
        self.set_profile_items(&imported.id, &DeckSet::from_config_profile(&imported));
        Ok(imported)
    }

    pub(super) fn dispatch_voice_profile_params(
        &mut self,
        node_index: usize,
        profile: &VoiceProfileConfig,
    ) -> Result<(), EngineError> {
        let mut params = Vec::with_capacity(10);
        params.push((
            voxid::engine::GraphNodeParamKey::VoiceTuningMode,
            profile.mode.to_param_f32(),
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::LatencyMode,
            profile.params.latency_mode.to_param_f32(),
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::PitchSemitones,
            profile.params.pitch_semitones,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::FormantShiftSt,
            profile.params.formant_shift_st,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::StereoWidthPct,
            profile.params.stereo_width_pct,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::MixPct,
            profile.params.mix_pct,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::BreathinessPct,
            profile.params.breathiness_pct,
        ));
        params.push((
            voxid::engine::GraphNodeParamKey::SpectralTiltDb,
            profile.params.spectral_tilt_db,
        ));
        if let Some(target_f0) = profile.target_f0_hz {
            params.push((voxid::engine::GraphNodeParamKey::TargetF0Hz, target_f0));
        }
        if let Some(baseline) = profile.baseline {
            params.push((
                voxid::engine::GraphNodeParamKey::BaselineF0Hz,
                baseline.f0_median_hz,
            ));
        }
        for (key, value) in params {
            self.dispatch_command(EngineCommand::SetGraphNodeParam {
                node_index,
                key,
                value,
            })?;
        }
        Ok(())
    }

    /// Applies `profile` to a single `VoiceProfile` node and dispatches live
    /// `SetGraphNodeParam` commands without restarting audio I/O (ADR 0122).
    pub fn set_voice_profile_node(
        &mut self,
        node_id: &str,
        profile: &VoiceProfileConfig,
    ) -> Result<(), EngineError> {
        let next = edit::apply_voice_profile_to_node(&self.config, node_id, profile)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.config.set(next.normalized());
        self.mark_dirty();
        if let Some(node_index) = self.resolve_graph_node_index(node_id) {
            self.dispatch_voice_profile_params(node_index, profile)?;
        }
        Ok(())
    }

    /// Runs speaker baseline calibration on `samples` and updates the node (and active profile if any).
    pub fn calibrate_voice_conversion_node(
        &mut self,
        node_id: &str,
        samples: &[f32],
        sample_rate_hz: u32,
    ) -> Result<SpeakerBaseline, EngineError> {
        let baseline = voxid::engine::calibrate_speaker_baseline(samples, sample_rate_hz)
            .ok_or_else(|| {
                EngineError::InvalidConfig("failed to extract voiced F0 baseline".to_string())
            })?;
        self.apply_voice_conversion_calibration(node_id, baseline)
    }

    /// 抽出済みの `SpeakerBaseline` を対象ノード（`SetGraphNodeParam` 経由）と
    /// アクティブプロファイルへ適用して保存する。
    pub fn apply_voice_conversion_calibration(
        &mut self,
        node_id: &str,
        baseline: SpeakerBaseline,
    ) -> Result<SpeakerBaseline, EngineError> {
        self.set_graph_node_param(
            node_id,
            "baseline_f0_hz",
            toml::Value::Float(f64::from(baseline.f0_median_hz)),
        )?;
        self.set_graph_node_param(
            node_id,
            "voice_tuning_mode",
            toml::Value::String(VoiceTuningMode::Sampled.as_str().to_string()),
        )?;
        if let Some(active_id) = self.config.active_profile.clone()
            && let Some(cached) = self.profiles.iter().find(|p| p.id == active_id).cloned()
        {
            self.change_profile(cached, |p| {
                let mut updated = edit::set_voice_profile_baseline(p, baseline, None)?;
                updated.mode = VoiceTuningMode::Sampled;
                Ok(updated)
            })?;
        }
        Ok(baseline)
    }
}
