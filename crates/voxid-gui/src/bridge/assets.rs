//! `assets` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;

/// Appends isolated endpoint nodes `in-{in_id}` and `out-{out_id}` to `graph` without edges
/// (root ADR 0221).
pub fn ensure_virtual_io_pair_graph_nodes(
    graph: &mut AudioGraphConfig,
    in_id: &str,
    in_name: &str,
    out_id: &str,
    out_name: &str,
) {
    let in_node_id = format!("in-{in_id}");
    if !graph.nodes.iter().any(|n| n.id == in_node_id) {
        let y = 80.0 + (graph.nodes.len() as f32) * 40.0;
        graph.nodes.push(GraphNodeConfig {
            id: in_node_id,
            kind: GraphNodeKind::Input,
            label: Some(in_name.to_string()),
            device_id: Some(in_id.to_string()),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 80.0, y },
            params: std::collections::BTreeMap::new(),
        });
    }
    let out_node_id = format!("out-{out_id}");
    if !graph.nodes.iter().any(|n| n.id == out_node_id) {
        let y = 80.0 + (graph.nodes.len() as f32) * 40.0;
        graph.nodes.push(GraphNodeConfig {
            id: out_node_id,
            kind: GraphNodeKind::Output,
            label: Some(out_name.to_string()),
            device_id: Some(out_id.to_string()),
            enabled: true,
            bypass: false,
            position: NodePosition { x: 560.0, y },
            params: std::collections::BTreeMap::new(),
        });
    }
}

/// Resolves the target category for an external file drop from UI state (ADR 0020).
#[must_use]
pub const fn resolve_external_drop_category(
    explicit_category: Option<AudioAssetCategory>,
    active_filter: Option<AudioAssetCategory>,
) -> AudioAssetCategory {
    if let Some(cat) = explicit_category {
        return cat;
    }
    match active_filter {
        Some(cat) => cat,
        None => AudioAssetCategory::Sfx,
    }
}

/// Shortest interval between two recording-state polls of the attached daemon in
/// [`GuiEngineBridge::take_ipc_recording_update`] (ADR 0070, root ADR 0226).
#[cfg(not(target_family = "wasm"))]
pub const RECORDING_STATE_POLL_INTERVAL: Duration = Duration::from_millis(250);

impl GuiEngineBridge {
    /// Replaces the [`AudioSourceCatalog`] implementation (useful for mock testing). The
    /// replacement is used instead of the attached daemon's catalog.
    pub fn set_catalog(&mut self, catalog: Box<dyn AudioSourceCatalog>) {
        self.catalog = catalog;
        self.last_catalog = None;
        self.catalog_overridden = true;
    }

    /// Returns the most recently fetched [`CatalogSnapshot`], if any.
    #[must_use]
    pub const fn catalog_snapshot(&self) -> Option<&CatalogSnapshot> {
        self.last_catalog.as_ref()
    }

    /// Refreshes and caches the [`CatalogSnapshot`] from the engine IPC or local catalog.
    pub fn refresh_catalog(&mut self) -> Result<CatalogSnapshot, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient
            && !self.catalog_overridden
            && let Ok(IpcResponse::Catalog(snap)) =
                self.send_attached_request(&IpcRequest::CatalogList)
        {
            self.last_catalog = Some(snap.clone());
            return Ok(snap);
        }
        let snap = self
            .catalog
            .snapshot()
            .map_err(|e| EngineError::Ipc(e.to_string()))?;
        self.last_catalog = Some(snap.clone());
        Ok(snap)
    }

    /// Validates catalog capability support and adds a typed input source.
    pub fn add_input_from_source(
        &mut self,
        id: &str,
        name: &str,
        source_kind: InputSourceKind,
        driver_device: Option<String>,
        app_selector: Option<AppAudioSelector>,
    ) -> Result<(), EngineError> {
        let snap = match self.last_catalog.clone() {
            Some(s) => s,
            None => self.refresh_catalog()?,
        };
        let next = add_input_from_catalog(
            &self.config,
            &snap,
            id,
            name,
            source_kind,
            driver_device,
            app_selector,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Validates catalog capability support and adds a typed output target.
    pub fn add_output_from_target(
        &mut self,
        id: &str,
        name: &str,
        target_kind: OutputTargetKind,
        driver_device: Option<String>,
    ) -> Result<(), EngineError> {
        let snap = match self.last_catalog.clone() {
            Some(s) => s,
            None => self.refresh_catalog()?,
        };
        let next =
            add_output_from_catalog(&self.config, &snap, id, name, target_kind, driver_device)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Adds a virtual input and a virtual output atomically in one structural config commit
    /// and save without adding any sends or graph edges, returning `(in_id, out_id)` (root ADR 0221).
    pub fn add_virtual_io_pair(&mut self) -> Result<(String, String), EngineError> {
        let snap = match self.last_catalog.clone() {
            Some(s) => s,
            None => self.refresh_catalog()?,
        };
        let (in_id, _) = next_unique_input_id_in(&self.config);
        let (out_id, _) = next_unique_output_id_in(&self.config);
        let (in_name, out_name) = next_unique_virtual_io_pair_names_in(&self.config);
        let next = add_input_from_catalog(
            &self.config,
            &snap,
            &in_id,
            &in_name,
            InputSourceKind::Virtual,
            None,
            None,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let mut next = add_output_from_catalog(
            &next,
            &snap,
            &out_id,
            &out_name,
            OutputTargetKind::Virtual,
            None,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(ref mut g) = next.graph {
            ensure_virtual_io_pair_graph_nodes(g, &in_id, &in_name, &out_id, &out_name);
        }
        self.apply_structural_config(next)?;
        Ok((in_id, out_id))
    }

    pub fn add_input_device(&mut self, id: &str, name: &str) -> Result<(), EngineError> {
        let next = edit::add_device(&self.config, DeviceKind::Input, id, name)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Resolves a UI [`ChannelId`] to `(device_id, is_input)`.
    #[must_use]
    pub fn resolve_channel_device(&self, cid: ChannelId) -> Option<(&str, bool)> {
        if let Some(out_idx) = cid.0.checked_sub(OUTPUT_CHANNEL_ID_OFFSET) {
            self.config
                .outputs
                .get(out_idx as usize)
                .map(|o| (o.id.as_str(), false))
        } else {
            self.config
                .inputs
                .get(cid.0 as usize)
                .map(|i| (i.id.as_str(), true))
        }
    }

    /// Adds a loop (`LoopAudio`) or one-shot (`OneShotAudio`) file audio source.
    pub fn add_file_audio_input(
        &mut self,
        id: &str,
        name: &str,
        source_kind: InputSourceKind,
        path: &str,
        auto_play: bool,
    ) -> Result<(), EngineError> {
        let next = edit::add_file_audio_input(&self.config, id, name, source_kind, path, auto_play)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)
    }

    /// Returns `base_dir(&self.config_path)`, the asset library including the effective
    /// recording directory, and scan depth options (ADR 0070).
    #[must_use]
    pub fn asset_scan_spec(&self) -> (Option<PathBuf>, AudioAssetLibraryConfig, AssetScanOptions) {
        let base_dir = {
            #[cfg(not(target_family = "wasm"))]
            {
                Some(vfs::base_dir(&self.config_path).to_path_buf())
            }
            #[cfg(target_family = "wasm")]
            {
                None
            }
        };
        let library = self.asset_library_with_recording_dir();
        let mut options = AssetScanOptions::default();

        let output_dir_unset = self
            .config
            .recording
            .output_dir
            .as_deref()
            .map(str::trim)
            .is_none_or(str::is_empty);
        if output_dir_unset {
            let rec_dir = self.effective_recording_dir();
            let rec_norm = normalize_asset_path(&rec_dir.to_string_lossy());
            let explicitly_listed = self.config.assets.asset_dirs.recorded.iter().any(|dir| {
                let trimmed = dir.trim();
                if trimmed.is_empty() {
                    return false;
                }
                let p = Path::new(trimmed);
                let resolved = if p.is_absolute() {
                    p.to_path_buf()
                } else if let Some(root) = base_dir.as_deref() {
                    let root_path: &std::path::Path = root;
                    root_path.join(p)
                } else {
                    p.to_path_buf()
                };
                normalize_asset_path(&resolved.to_string_lossy()) == rec_norm
            });
            if !explicitly_listed {
                options.shallow_recorded_dirs.push(rec_norm);
            }
        }

        (base_dir, library, options)
    }

    /// Scans configured asset directories and manual entries into an [`AudioAssetCatalog`] (ADR 0019, ADR 0026, ADR 0070).
    #[must_use]
    pub fn scan_audio_assets(&self) -> AudioAssetCatalog {
        let (base_dir, library, options) = self.asset_scan_spec();
        AudioAssetCatalog::scan_from_config_dir(base_dir.as_deref(), &library, &options)
    }

    /// Non-destructively copies externally dropped audio files into `category` (ADR 0020, ADR 0126).
    #[cfg(not(target_family = "wasm"))]
    pub fn import_external_assets(
        &self,
        category: AudioAssetCategory,
        source_paths: &[PathBuf],
    ) -> Result<vfs::AssetImportReport, EngineError> {
        vfs::import_external_assets(
            &self.config_path,
            &self.config.assets.asset_dirs,
            category,
            source_paths,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))
    }

    /// Registers a manual audio asset entry in `config.toml` without disturbing active audio (ADR 0019).
    pub fn register_manual_asset(
        &mut self,
        name: &str,
        path: &str,
        category: AudioAssetCategory,
    ) -> Result<(), EngineError> {
        let next = edit::register_manual_asset(&self.config, name, path, category)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.persist_metadata_only(next)
    }

    /// Unregisters a manual audio asset entry from `config.toml` without disturbing active audio (ADR 0019).
    pub fn unregister_manual_asset(&mut self, path: &str) -> Result<(), EngineError> {
        let next = edit::unregister_manual_asset(&self.config, path)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.persist_metadata_only(next)
    }

    fn prepare_file_audio_input_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
        group_id: Option<&str>,
        source_kind: InputSourceKind,
        auto_play: bool,
        role: LoopAudioRole,
    ) -> Result<(String, VoxidConfig), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            SymphoniaAudioDecoder.decode_stereo_48khz(Path::new(&asset.path))?;
        }
        let (id, _) = self.next_unique_input_id();
        let mut next = edit::add_file_audio_input_with_role(
            &self.config,
            &id,
            &asset.name,
            source_kind,
            &asset.path,
            auto_play,
            role,
        )
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(gid) = group_id {
            next = edit::assign_device_group(&next, Some(DeviceKind::Input), &id, Some(gid))
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        }
        Ok((id, next))
    }

    /// Adds a file audio input from a catalog asset entry, validating the audio file before mutating state (ADR 0019, ADR 0126, ADR 0213).
    pub fn add_file_audio_input_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
        group_id: Option<&str>,
        loop_override: Option<bool>,
    ) -> Result<String, EngineError> {
        let (source_kind, auto_play) = resolve_drop_source_kind(asset.category, loop_override);
        let role = resolve_drop_loop_role(asset.category);
        let (id, next) = self.prepare_file_audio_input_from_asset(
            asset,
            group_id,
            source_kind,
            auto_play,
            role,
        )?;
        self.apply_structural_config(next)?;
        Ok(id)
    }

    /// Adds an asset as a BGM-role `LoopAudio` input with `auto_play = false` for the BGM deck (ADR 0209, ADR 0213).
    pub fn add_bgm_track_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
    ) -> Result<String, EngineError> {
        let (id, next) = self.prepare_file_audio_input_from_asset(
            asset,
            None,
            InputSourceKind::LoopAudio,
            false,
            LoopAudioRole::Bgm,
        )?;
        self.apply_structural_config(next)?;
        Ok(id)
    }

    /// Adds an asset as a Foley-role `LoopAudio` input with `auto_play = false` for Foley Loops (ADR 0213).
    pub fn add_foley_loop_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
    ) -> Result<String, EngineError> {
        let (id, next) = self.prepare_file_audio_input_from_asset(
            asset,
            None,
            InputSourceKind::LoopAudio,
            false,
            LoopAudioRole::Foley,
        )?;
        self.apply_structural_config(next)?;
        Ok(id)
    }

    /// Switches a `LoopAudio` input between [`LoopAudioRole::Bgm`] and [`LoopAudioRole::Foley`] (ADR 0213).
    pub fn set_loop_audio_role(
        &mut self,
        id: &str,
        role: LoopAudioRole,
    ) -> Result<(), EngineError> {
        let next = edit::set_loop_audio_role(&self.config, id, role)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)?;
        self.set_loop_playing(id, false)
    }

    /// Adds an `SeQueue` input channel, creating a new `SeQueueConfig` when `queue_id` is `None` or unconfigured (ADR 0076).
    pub fn add_se_queue_input(
        &mut self,
        queue_id: Option<&str>,
        name: Option<&str>,
    ) -> Result<String, EngineError> {
        let (resolved_id, resolved_name) = match queue_id {
            Some(id) => {
                let fallback = self
                    .config
                    .se_queues
                    .iter()
                    .find(|q| q.id == id)
                    .map(|q| q.name.as_str())
                    .unwrap_or(id);
                (id.to_string(), name.unwrap_or(fallback).to_string())
            }
            None => {
                let (gen_id, gen_name) = self.next_unique_se_queue_id();
                (gen_id, name.map_or(gen_name, str::to_string))
            }
        };
        let max_queue_len = self
            .config
            .se_queues
            .iter()
            .find(|q| q.id == resolved_id)
            .map_or(DEFAULT_SE_QUEUE_CAPACITY, |q| q.max_queue_len);
        let next =
            edit::add_se_queue_input(&self.config, &resolved_id, &resolved_name, max_queue_len)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)?;
        Ok(resolved_id)
    }

    fn build_se_button_config(
        &self,
        asset: &AudioAssetEntry,
        preferred_queue_id: Option<&str>,
    ) -> Result<(VoxidConfig, SeButtonConfig), EngineError> {
        let mut next = self.config.clone();
        let target_queue_id = if let Some(qid) = preferred_queue_id
            && self.config.se_queues.iter().any(|q| q.id == qid)
            && self.config.is_se_queue_input_enabled(qid)
        {
            qid.to_string()
        } else if let Some(q) = self
            .config
            .se_queues
            .iter()
            .find(|q| self.config.is_se_queue_input_enabled(&q.id))
        {
            q.id.clone()
        } else if let Some(unlinked) = self.unlinked_se_queues().into_iter().next() {
            next = edit::add_se_queue_input(
                &next,
                &unlinked.id,
                &unlinked.name,
                unlinked.max_queue_len,
            )
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            unlinked.id
        } else {
            let (new_qid, new_qname) = self.next_unique_se_queue_id();
            next = edit::add_se_queue_input(&next, &new_qid, &new_qname, DEFAULT_SE_QUEUE_CAPACITY)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            new_qid
        };

        let btn_id = self.next_unique_se_button_id(&asset.name);
        let label = if asset.name.trim().is_empty() {
            btn_id.clone()
        } else {
            asset.name.clone()
        };
        let button = SeButtonConfig {
            id: btn_id,
            label,
            queue_id: target_queue_id,
            asset_path: asset.path.clone(),
            shortcut: None,
        };
        next = edit::add_se_button(&next, button.clone())
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        Ok((next, button))
    }

    /// Applies an SE pad button using a pre-decoded clip, avoiding duplicate decoding in-process (ADR 0210).
    pub fn apply_predecoded_se_button(
        &mut self,
        asset: &AudioAssetEntry,
        preferred_queue_id: Option<&str>,
        clip: voxid::file_source::DecodedAudioClip,
    ) -> Result<SeButtonConfig, EngineError> {
        let (next, button) = self.build_se_button_config(asset, preferred_queue_id)?;
        if let Some(rt) = &mut self.runtime {
            rt.stage_predecoded_clip(Path::new(&asset.path), clip);
        }
        self.apply_structural_config(next)?;
        Ok(button)
    }

    /// Registers an audio asset as an SE pad button, resolving or creating an enabled `SeQueue` input (ADR 0076).
    pub fn add_se_button_from_asset(
        &mut self,
        asset: &AudioAssetEntry,
        preferred_queue_id: Option<&str>,
    ) -> Result<SeButtonConfig, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            let clip = SymphoniaAudioDecoder.decode_stereo_48khz(Path::new(&asset.path))?;
            self.apply_predecoded_se_button(asset, preferred_queue_id, clip)
        }
        #[cfg(target_family = "wasm")]
        {
            let (next, button) = self.build_se_button_config(asset, preferred_queue_id)?;
            self.apply_structural_config(next)?;
            Ok(button)
        }
    }

    #[doc(hidden)]
    pub fn apply_structural_config_for_test(
        &mut self,
        next: VoxidConfig,
    ) -> Result<(), EngineError> {
        self.apply_structural_config(next)
    }

    /// Switches a file audio input between loop (`LoopAudio`) and one-shot (`OneShotAudio`) mode (ADR 0019).
    pub fn set_file_playback_loop_enabled(
        &mut self,
        id: &str,
        loop_enabled: bool,
    ) -> Result<(), EngineError> {
        let next = edit::set_file_playback_loop_enabled(&self.config, id, loop_enabled)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        self.apply_structural_config(next)?;
        self.set_loop_playing(id, loop_enabled)
    }

    /// Triggers playback from frame 0 for a file audio input (`OneShotAudio` or `LoopAudio`).
    pub fn trigger_one_shot(&mut self, id: &str) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            let Some(input_id) = rt.input_id(id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            return rt.send_command(EngineCommand::TriggerOneShot { id: input_id });
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self
                .send_attached_request(&IpcRequest::InputTrigger { id: id.to_string() })?
            {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Stops playback for a file audio input (`OneShotAudio` or `LoopAudio`).
    pub fn stop_file_source(&mut self, id: &str) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            let Some(input_id) = rt.input_id(id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            return rt.send_command(EngineCommand::StopFileSource { id: input_id });
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self
                .send_attached_request(&IpcRequest::InputStop { id: id.to_string() })?
            {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    pub(super) fn ensure_bgm_deck_enabled(&self) -> Result<(), EngineError> {
        if !self.config.has_enabled_loop_audio_input() {
            return Err(EngineError::InvalidConfig(
                "no enabled LoopAudio input configured for BGM deck".to_string(),
            ));
        }
        Ok(())
    }

    pub(super) fn ensure_loop_audio_track_enabled(
        &self,
        track_id: &str,
    ) -> Result<(), EngineError> {
        if !self.config.is_loop_audio_input_enabled(track_id) {
            return Err(EngineError::InvalidConfig(format!(
                "BGM track `{track_id}` is disabled or not a LoopAudio input"
            )));
        }
        Ok(())
    }

    pub(super) fn ensure_se_queue_enabled(&self, queue_id: &str) -> Result<(), EngineError> {
        if !self.config.is_se_queue_input_enabled(queue_id) {
            return Err(EngineError::InvalidConfig(format!(
                "no enabled SeQueue input configured for queue `{queue_id}`"
            )));
        }
        Ok(())
    }

    /// Starts or resumes BGM deck playback and persists active track/mode/fade settings (ADR 0041).
    pub fn bgm_play(
        &mut self,
        track_id: Option<&str>,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        if let Some(id) = track_id {
            self.ensure_loop_audio_track_enabled(id)?;
        }
        if let Some(id) = track_id {
            self.config.bgm_deck.active_track_id = Some(id.to_string());
        }
        if let Some(m) = mode {
            self.config.bgm_deck.transition_mode = m;
        }
        if let Some(sec) = fade_seconds {
            self.config.bgm_deck.fade_seconds = BgmDeckConfig::clamp_fade_seconds(sec);
        }
        if let Some(rt) = &mut self.runtime {
            rt.bgm_play(track_id, mode, fade_seconds)?;
            self.config.bgm_deck = rt.config().bgm_deck.clone();
            self.mark_dirty();
            return Ok(());
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            match self.send_attached_request(&IpcRequest::BgmPlay {
                track_id: track_id.map(str::to_string),
                mode,
                fade_seconds,
            })? {
                IpcResponse::Ok => {}
                IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                _ => {}
            }
        }
        self.mark_dirty();
        Ok(())
    }

    /// Stops BGM deck playback (instant or fade out) (ADR 0041).
    pub fn bgm_stop(
        &mut self,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        if let Some(rt) = &mut self.runtime {
            return rt.bgm_stop(mode, fade_seconds);
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::BgmStop { mode, fade_seconds })? {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Switches the active BGM track and persists config (ADR 0041).
    pub fn bgm_switch(
        &mut self,
        track_id: &str,
        mode: Option<BgmTransitionMode>,
        fade_seconds: Option<f32>,
    ) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        self.ensure_loop_audio_track_enabled(track_id)?;
        self.config.bgm_deck.active_track_id = Some(track_id.to_string());
        if let Some(m) = mode {
            self.config.bgm_deck.transition_mode = m;
        }
        if let Some(sec) = fade_seconds {
            self.config.bgm_deck.fade_seconds = BgmDeckConfig::clamp_fade_seconds(sec);
        }
        if let Some(rt) = &mut self.runtime {
            rt.bgm_switch(track_id, mode, fade_seconds)?;
            self.config.bgm_deck = rt.config().bgm_deck.clone();
            self.mark_dirty();
            return Ok(());
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            match self.send_attached_request(&IpcRequest::BgmSwitch {
                track_id: track_id.to_string(),
                mode,
                fade_seconds,
            })? {
                IpcResponse::Ok => {}
                IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                _ => {}
            }
        }
        self.mark_dirty();
        Ok(())
    }

    /// Sets the BGM fade duration (clamped to `0.1..=10.0`s) and persists config (ADR 0041).
    pub fn bgm_set_fade(&mut self, fade_seconds: f32) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        let clamped = BgmDeckConfig::clamp_fade_seconds(fade_seconds);
        self.config.bgm_deck.fade_seconds = clamped;
        if let Some(rt) = &mut self.runtime {
            rt.bgm_set_fade(clamped)?;
            self.config.bgm_deck = rt.config().bgm_deck.clone();
            self.mark_dirty();
            return Ok(());
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            match self.send_attached_request(&IpcRequest::BgmSetFade {
                fade_seconds: clamped,
            })? {
                IpcResponse::Ok => {}
                IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                _ => {}
            }
        }
        self.mark_dirty();
        Ok(())
    }

    /// Sets the BGM transition mode (`Instant` or `Fade`) and persists config (ADR 0041).
    pub fn bgm_set_transition_mode(&mut self, mode: BgmTransitionMode) -> Result<(), EngineError> {
        self.ensure_bgm_deck_enabled()?;
        self.config.bgm_deck.transition_mode = mode;
        self.mark_dirty();
        Ok(())
    }

    /// Enqueues an SE clip onto `queue_id` by button id or asset path (ADR 0041).
    pub fn se_enqueue(
        &mut self,
        queue_id: &str,
        button_or_asset_id: &str,
    ) -> Result<(), EngineError> {
        self.ensure_se_queue_enabled(queue_id)?;
        if let Some(rt) = &mut self.runtime {
            return rt.se_enqueue(queue_id, button_or_asset_id);
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::SeEnqueue {
                queue_id: queue_id.to_string(),
                button_or_asset_id: button_or_asset_id.to_string(),
            })? {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Clears queued waiting SE items in `queue_id` (ADR 0041).
    pub fn se_clear_queue(&mut self, queue_id: &str) -> Result<(), EngineError> {
        self.ensure_se_queue_enabled(queue_id)?;
        if let Some(rt) = &mut self.runtime {
            return rt.se_clear_queue(queue_id);
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::SeClearQueue {
                queue_id: queue_id.to_string(),
            })? {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Returns live SE queue status entries (active + queued counts) (ADR 0041).
    pub fn se_queue_status(
        &self,
        queue_id: Option<&str>,
    ) -> Result<Vec<SeQueueStatusEntry>, EngineError> {
        if let Some(rt) = &self.runtime {
            return rt.se_queue_status(queue_id);
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::SeQueueStatus {
                queue_id: queue_id.map(str::to_string),
            })? {
                IpcResponse::SeQueueStatus(entries) => Ok(entries),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(Vec::new()),
            };
        }
        Ok(self
            .config
            .se_queues
            .iter()
            .filter(|q| queue_id.is_none_or(|id| id == q.id))
            .map(|q| SeQueueStatusEntry {
                queue_id: q.id.clone(),
                name: q.name.clone(),
                active: 0,
                queued: 0,
                capacity: q.max_queue_len,
                rejected: 0,
            })
            .collect())
    }

    /// Starts or stops loop playback for a `LoopAudio` input.
    pub fn set_loop_playing(&mut self, id: &str, playing: bool) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            let Some(input_id) = rt.input_id(id) else {
                return Err(EngineError::InvalidConfig(format!("unknown input `{id}`")));
            };
            return rt.send_command(EngineCommand::SetLoopPlaying {
                id: input_id,
                playing,
            });
        }
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::InputLoopPlay {
                id: id.to_string(),
                playing,
            })? {
                IpcResponse::Ok => Ok(()),
                IpcResponse::Error { message, .. } => Err(EngineError::Ipc(message)),
                _ => Ok(()),
            };
        }
        Ok(())
    }

    /// Returns the effective recording output directory (ADR 0026).
    #[must_use]
    pub fn effective_recording_dir(&self) -> PathBuf {
        #[cfg(not(target_family = "wasm"))]
        {
            vfs::resolve_recording_dir(
                &self.config_path,
                self.config.recording.output_dir.as_deref(),
            )
        }
        #[cfg(target_family = "wasm")]
        {
            PathBuf::from("recordings")
        }
    }

    /// Returns a copy of `config.assets` whose `asset_dirs.recorded` includes
    /// the current effective recording directory so `Recorded` scans find new WAVs.
    #[must_use]
    pub fn asset_library_with_recording_dir(&self) -> AudioAssetLibraryConfig {
        let mut library = self.config.assets.clone();
        let rec_dir = self.effective_recording_dir().display().to_string();
        if !rec_dir.is_empty() && !library.asset_dirs.recorded.iter().any(|d| d == &rec_dir) {
            library.asset_dirs.recorded.push(rec_dir);
        }
        library
    }

    /// Returns whether the embedded runtime is currently recording (ADR 0070).
    #[must_use]
    pub fn is_runtime_recording_active(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|rt| rt.status().recording_active)
    }

    /// Returns the daemon status once when another IPC client changed the recording state or
    /// output path (ADR 0070). Polls the attached daemon at most every
    /// [`RECORDING_STATE_POLL_INTERVAL`] (root ADR 0226).
    pub fn take_ipc_recording_update(&mut self) -> Option<AudioEngineStatus> {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.mode != RuntimeMode::AttachedClient || self.shut_down {
                return None;
            }
            let now = Instant::now();
            if self
                .last_recording_poll
                .is_some_and(|last| now.duration_since(last) < RECORDING_STATE_POLL_INTERVAL)
            {
                return None;
            }
            self.last_recording_poll = Some(now);
            let Ok(IpcResponse::Status(status)) = self.send_attached_request(&IpcRequest::Status)
            else {
                return None;
            };
            self.observe_recording_status(&status).then_some(status)
        }
        #[cfg(target_family = "wasm")]
        None
    }

    /// Records the daemon's recording state and returns `true` when it differs from the
    /// state seen before (root ADR 0226).
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn observe_recording_status(&mut self, status: &AudioEngineStatus) -> bool {
        let seen = (
            status.recording_active,
            status.recording_output_path.clone(),
        );
        let changed = self
            .observed_recording
            .as_ref()
            .is_some_and(|prev| *prev != seen);
        self.observed_recording = Some(seen);
        changed
    }

    /// Starts audio recording using `config.recording.target` and `config.recording.output_dir`.
    pub fn start_recording(&mut self) -> Result<AudioEngineStatus, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            let target = Some(self.config.recording.target.clone());
            if let Some(rt) = self.runtime.as_mut() {
                let _ = rt.start_recording(&self.config_path, target)?;
                return Ok(self.status());
            }
            if self.mode == RuntimeMode::AttachedClient {
                match self.send_attached_request(&IpcRequest::StartRecording { target })? {
                    IpcResponse::Status(status) => {
                        self.observe_recording_status(&status);
                        return Ok(status);
                    }
                    IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                    _ => return Ok(self.status()),
                }
            }
            Err(EngineError::NotRunning)
        }
        #[cfg(target_family = "wasm")]
        {
            Err(EngineError::UnsupportedTarget(
                "local WAV recording is unavailable in browser trial mode".to_string(),
            ))
        }
    }

    /// Stops the active audio recording and finalizes the WAV header.
    pub fn stop_recording(&mut self) -> Result<AudioEngineStatus, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(rt) = self.runtime.as_mut() {
                let _ = rt.stop_recording()?;
                return Ok(self.status());
            }
            if self.mode == RuntimeMode::AttachedClient {
                match self.send_attached_request(&IpcRequest::StopRecording)? {
                    IpcResponse::Status(status) => {
                        self.observe_recording_status(&status);
                        return Ok(status);
                    }
                    IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                    _ => return Ok(self.status()),
                }
            }
            Err(EngineError::NotRunning)
        }
        #[cfg(target_family = "wasm")]
        {
            Err(EngineError::UnsupportedTarget(
                "local WAV recording is unavailable in browser trial mode".to_string(),
            ))
        }
    }

    /// Validates and persists `assets.asset_dirs` to `config.toml` without interrupting audio (ADR 0128).
    pub fn save_asset_dirs(&mut self, asset_dirs: AudioAssetDirsConfig) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.assets.asset_dirs = asset_dirs;
        self.persist_metadata_only(next)
    }

    /// Validates and persists `recording.output_dir` and `recording.target` to `config.toml`.
    pub fn save_recording_settings(
        &mut self,
        output_dir: Option<String>,
        target: RecordingTarget,
    ) -> Result<(), EngineError> {
        let mut next = self.config.clone();
        next.recording.output_dir = output_dir.clone();
        next.recording.target = target;
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        #[cfg(not(target_family = "wasm"))]
        {
            self.save_config_and_record(&next)?;
            if let Some(rt) = self.runtime.as_mut() {
                rt.set_recording_output_dir(output_dir)?;
                rt.reload_config(next.clone())?;
            } else if self.mode == RuntimeMode::AttachedClient {
                match self
                    .send_attached_request(&IpcRequest::SetRecordingOutputDir { output_dir })?
                {
                    IpcResponse::Ok => {}
                    IpcResponse::Error { message, .. } => return Err(EngineError::Ipc(message)),
                    _ => {}
                }
                let _ = self.send_attached_request(&IpcRequest::ReloadConfig)?;
                let _ = self.refresh_io_diagnostics();
            }
        }
        self.config = next;
        self.pending_save = false;
        #[cfg(not(target_family = "wasm"))]
        {
            self.last_dirty_at = None;
        }
        Ok(())
    }

    /// Decodes an audio file into a 48 kHz stereo clip for the foley waveform editor (ADR 0063, ADR 0126).
    pub fn decode_audio_file_for_editor(
        &self,
        path: &Path,
    ) -> Result<DecodedAudioClip, EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            SymphoniaAudioDecoder.decode_stereo_48khz(path)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = path;
            Err(EngineError::InvalidConfig(
                "ローカルファイル読み込みはブラウザ試用モードでは利用できません（バイト列デコードを使用してください）".to_string(),
            ))
        }
    }

    /// Decodes in-memory audio bytes into a 48 kHz stereo clip for the foley waveform editor
    /// on all targets including `wasm32` (ADR 0126).
    pub fn decode_audio_bytes_for_editor(
        &self,
        bytes: &[u8],
        format_hint: Option<AudioFormat>,
    ) -> Result<DecodedAudioClip, EngineError> {
        SymphoniaAudioDecoder.decode_bytes(bytes, format_hint)
    }

    /// Loads a temporary edited clip into the audio graph's non-persistent preview slot (ADR 0063).
    pub fn load_foley_preview_clip(
        &mut self,
        clip: DecodedAudioClip,
        auto_play: bool,
    ) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            return rt.send_command(EngineCommand::LoadPreviewClip { clip, auto_play });
        }
        Ok(())
    }

    /// Stops playback on the audio graph's non-persistent preview slot (ADR 0063).
    pub fn stop_foley_preview(&mut self) -> Result<(), EngineError> {
        if let Some(rt) = &mut self.runtime {
            return rt.send_command(EngineCommand::StopPreview);
        }
        Ok(())
    }

    /// Returns the lock-free foley preview cursor in frames (ADR 0063).
    #[must_use]
    pub fn foley_preview_cursor_frames(&self) -> u64 {
        self.runtime
            .as_ref()
            .map_or(0, AudioEngineRuntime::preview_cursor_frames)
    }

    /// Returns `true` while the foley preview slot is actively playing (ADR 0063).
    #[must_use]
    pub fn is_foley_preview_playing(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(AudioEngineRuntime::is_preview_playing)
    }

    /// Persists edited audio bytes in `export_format` (`SaveAsNew` or `OverwriteWithBackup`)
    /// and reloads any matching `LoopAudio` / `OneShotAudio` / `SeButton` file sources on
    /// overwrite (ADR 0063, ADR 0126).
    pub fn save_edited_foley_audio(
        &mut self,
        source_path: &Path,
        audio_bytes: &[u8],
        export_format: AudioExportFormat,
        overwrite_with_backup: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            let mode = if overwrite_with_backup {
                vfs::SaveEditedWavMode::OverwriteWithBackup
            } else {
                vfs::SaveEditedWavMode::SaveAsNew
            };
            let report = vfs::save_edited_audio(source_path, audio_bytes, export_format, mode)
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
            if report.backup_path.is_some() {
                let references_source = self.config.inputs.iter().any(|inp| {
                    matches!(
                        inp.source_kind,
                        InputSourceKind::LoopAudio | InputSourceKind::OneShotAudio
                    ) && inp
                        .audio_file
                        .as_ref()
                        .is_some_and(|f| Path::new(&f.path) == source_path)
                }) || self
                    .config
                    .se_buttons
                    .iter()
                    .any(|btn| Path::new(&btn.asset_path) == source_path);
                if references_source && let Some(rt) = &mut self.runtime {
                    rt.invalidate_file_source_cache(Some(source_path));
                    for (id, err) in rt.load_file_sources(&SymphoniaAudioDecoder) {
                        let msg = format!("failed to load audio file for `{id}`: {err}");
                        crate::degraded::push_recent_io_warning(&mut self.recent_io_warnings, msg);
                    }
                }
            }
            Ok((report.output_path, report.backup_path))
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = (
                source_path,
                audio_bytes,
                export_format,
                overwrite_with_backup,
            );
            Err(EngineError::InvalidConfig(
                "ローカルファイル保存はブラウザ試用モードでは利用できません".to_string(),
            ))
        }
    }

    /// Backward-compatible WAV-only wrapper for [`Self::save_edited_foley_audio`] (ADR 0063).
    pub fn save_edited_foley_wav(
        &mut self,
        source_path: &Path,
        wav_bytes: &[u8],
        overwrite_with_backup: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), EngineError> {
        self.save_edited_foley_audio(
            source_path,
            wav_bytes,
            AudioExportFormat::WavF32,
            overwrite_with_backup,
        )
    }
}
