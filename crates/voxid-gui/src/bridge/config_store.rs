//! `config_store` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;

/// Debounce interval before flushing single-parameter edits to `config.toml` (ADR 0072).
#[cfg(not(target_family = "wasm"))]
pub const SAVE_DEBOUNCE: Duration = Duration::from_secs(5);

/// Resolves the `config.toml` path in order: CLI `--config`, `VOXID_CONFIG`,
/// existing `./config.toml`, then OS standard user config directory (root ADR 0202).
#[must_use]
pub fn resolve_config_path(cli_arg: Option<&Path>, env_val: Option<&str>) -> PathBuf {
    #[cfg(not(target_family = "wasm"))]
    {
        voxid::fs::resolve_default_config_path(cli_arg, env_val)
    }
    #[cfg(target_family = "wasm")]
    {
        if let Some(p) = cli_arg {
            return p.to_path_buf();
        }
        if let Some(s) = env_val
            && !s.is_empty()
        {
            return PathBuf::from(s);
        }
        PathBuf::from("config.toml")
    }
}

/// 外部ファイル変更検知後のデバウンス時間（エディタの原子的保存や連続書き込みの安定待ち）。
pub const CONFIG_WATCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);

/// OS ネイティブウォッチャ（notify::RecommendedWatcher）からメインスレッドへ送るイベント。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigWatchEvent {
    /// `config_path` に関わる作成、変更、またはリネームを検知した。
    PathModified,
}

/// 外部設定反映の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigReloadOutcome {
    /// 自己書き出しまたは論理差分なしのため無視した。
    Ignored,
    /// 有効な変更を反映した。
    Applied { ui_layout_changed: bool },
    /// パースまたは検証に失敗したため既存状態を維持した。
    Rejected(String),
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn start_config_watcher(
    config_path: &Path,
) -> (
    Option<notify::RecommendedWatcher>,
    Option<std::sync::mpsc::Receiver<ConfigWatchEvent>>,
) {
    let watch_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Some(target_file_name) = config_path.file_name().map(|n| n.to_os_string()) else {
        return (None, None);
    };
    let (tx, rx) = std::sync::mpsc::channel::<ConfigWatchEvent>();
    let Ok(mut watcher) = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else {
            return;
        };
        let is_relevant_kind = matches!(
            event.kind,
            notify::EventKind::Create(_) | notify::EventKind::Modify(_) | notify::EventKind::Any
        );
        if is_relevant_kind
            && event
                .paths
                .iter()
                .any(|p| p.file_name().map(|f| f.to_os_string()) == Some(target_file_name.clone()))
        {
            let _ = tx.send(ConfigWatchEvent::PathModified);
        }
    }) else {
        return (None, None);
    };
    if watcher
        .watch(watch_dir, notify::RecursiveMode::NonRecursive)
        .is_err()
    {
        return (None, None);
    }
    (Some(watcher), Some(rx))
}

pub(super) fn config_requires_audio_reload(current: &VoxidConfig, next: &VoxidConfig) -> bool {
    let mut current_audio = current.clone();
    current_audio.ui_layout = next.ui_layout.clone();
    current_audio.window_bounds = next.window_bounds.clone();
    current_audio.recording = next.recording.clone();
    current_audio.assets = next.assets.clone();
    current_audio.input_order = next.input_order.clone();
    current_audio.output_order = next.output_order.clone();
    current_audio != *next
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn save_config_and_record_parts(
    config_path: &Path,
    cfg: &VoxidConfig,
    config_profiles: &mut Vec<ConfigProfile>,
    last_written_toml: &mut Option<String>,
    config_save_count: &mut u64,
) -> Result<(), EngineError> {
    vfs::save_config(config_path, cfg).map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    if let Some(ref active_cp_id) = cfg.active_config_profile {
        let existing = vfs::load_config_profile(config_path, active_cp_id).ok();
        let (name, description, include_audio) = match existing {
            Some(ref cp) => (cp.name.clone(), cp.description.clone(), cp.audio.is_some()),
            None => (active_cp_id.clone(), None, false),
        };
        let updated =
            ConfigProfile::from_config(active_cp_id, name, description, include_audio, cfg);
        vfs::save_config_profile(config_path, &updated)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(slot) = config_profiles.iter_mut().find(|p| p.id == *active_cp_id) {
            *slot = updated;
        } else {
            config_profiles.push(updated);
            config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
    }
    if let Ok(toml_str) = cfg.to_toml_string() {
        *last_written_toml = Some(toml_str);
    }
    *config_save_count = config_save_count.saturating_add(1);
    Ok(())
}

impl GuiEngineBridge {
    /// Returns whether there are unsaved configuration edits pending debounced flush.
    #[must_use]
    pub const fn pending_save(&self) -> bool {
        self.pending_save
    }

    /// Returns the number of times `config.toml` has been persisted by this bridge.
    #[must_use]
    pub const fn config_save_count(&self) -> u64 {
        self.config_save_count
    }

    /// Backdates `last_dirty_at` for tests so 5s debounce expiry can be verified without sleeping.
    #[cfg(not(target_family = "wasm"))]
    pub fn backdate_dirty_for_test(&mut self, elapsed: Duration) {
        if self.pending_save {
            self.last_dirty_at = Instant::now().checked_sub(elapsed);
        }
    }

    #[must_use]
    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn save_config_and_record(&mut self, cfg: &VoxidConfig) -> Result<(), EngineError> {
        save_config_and_record_parts(
            &self.config_path,
            cfg,
            &mut self.config_profiles,
            &mut self.last_written_toml,
            &mut self.config_save_count,
        )
    }

    /// Injects a test `ConfigWatchEvent` receiver to simulate OS file notifications without waiting.
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_config_watch_rx_for_test(
        &mut self,
        rx: std::sync::mpsc::Receiver<ConfigWatchEvent>,
    ) {
        self.config_watch_rx = Some(rx);
    }

    /// Polls the non-blocking `config.toml` watcher channel and applies updates after
    /// `CONFIG_WATCH_DEBOUNCE` (150 ms) has elapsed since the last event.
    pub fn poll_config_watch(&mut self) -> Option<ConfigReloadOutcome> {
        #[cfg(not(target_family = "wasm"))]
        {
            let mut received_any = false;
            if let Some(rx) = &self.config_watch_rx {
                while rx.try_recv().is_ok() {
                    received_any = true;
                }
            }
            if received_any {
                self.pending_config_reload_at = Some(std::time::Instant::now());
                return None;
            }
            let triggered_at = self.pending_config_reload_at?;
            if triggered_at.elapsed() < CONFIG_WATCH_DEBOUNCE {
                return None;
            }
            self.pending_config_reload_at = None;
            let raw_text = match std::fs::read_to_string(&self.config_path) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return None;
                }
                Err(err) => {
                    return Some(ConfigReloadOutcome::Rejected(format!(
                        "failed to read config.toml: {err}"
                    )));
                }
            };
            Some(self.apply_external_config_str(&raw_text))
        }
        #[cfg(target_family = "wasm")]
        {
            None
        }
    }

    /// Parses, validates, and applies an externally modified `config.toml` string
    /// without writing back to disk.
    pub fn apply_external_config_str(&mut self, raw_text: &str) -> ConfigReloadOutcome {
        if self.last_written_toml.as_deref() == Some(raw_text) {
            return ConfigReloadOutcome::Ignored;
        }
        let (next, migration) = match VoxidConfig::from_toml_str_with_report(raw_text) {
            Ok(loaded) => loaded,
            Err(err) => {
                return ConfigReloadOutcome::Rejected(format!(
                    "failed to parse config.toml: {err}"
                ));
            }
        };
        if let Err(err) = next.validate() {
            return ConfigReloadOutcome::Rejected(format!("invalid config.toml: {err}"));
        }
        let norm = next.normalized();
        if norm == self.config.normalized() {
            if let Some(report) = migration {
                self.announce_migration(&report);
            }
            return ConfigReloadOutcome::Ignored;
        }

        let ui_layout_changed =
            self.config.ui_layout != norm.ui_layout || self.config.se_queues != norm.se_queues;
        if config_requires_audio_reload(&self.config, &norm) {
            if let Err(err) = self.apply_structural_config_impl(norm, false) {
                return ConfigReloadOutcome::Rejected(format!(
                    "failed to apply config.toml: {err}"
                ));
            }
        } else {
            self.config = norm;
            self.sync_runtime_config();
            self.pending_save = false;
            #[cfg(not(target_family = "wasm"))]
            {
                self.last_dirty_at = None;
            }
        }

        if let Some(report) = migration {
            self.announce_migration(&report);
        }
        ConfigReloadOutcome::Applied { ui_layout_changed }
    }

    /// Tells the user what the root ADR 0223 migration moved, and schedules a save so that the
    /// next start finds a migrated `config.toml`. The save keeps a copy of the original text.
    pub(super) fn announce_migration(&mut self, report: &voxid::config::MigrationReport) {
        self.notices.push(report.summary());
        // A daemon older than ADR 0223 still reports file inputs, which cannot be saved.
        if !voxid::config::has_file_audio_inputs(&self.config.inputs) {
            self.mark_dirty();
        }
    }

    /// Flushes pending debounced `config.toml` saves if `SAVE_DEBOUNCE` (5 s) has elapsed.
    pub fn flush_debounced_save(&mut self) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.pending_save
                && let Some(dirty_at) = self.last_dirty_at
                && dirty_at.elapsed() >= SAVE_DEBOUNCE
            {
                let cfg = self.config.clone();
                self.save_config_and_record(&cfg)?;
                self.pending_save = false;
                self.last_dirty_at = None;
            }
        }
        Ok(())
    }

    /// Immediately flushes any pending debounced save to `config.toml`.
    pub fn flush_pending_save(&mut self) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.pending_save {
                let cfg = self.config.clone();
                self.save_config_and_record(&cfg)?;
                self.pending_save = false;
                self.last_dirty_at = None;
            }
        }
        Ok(())
    }

    /// Persists the current in-memory configuration to `config.toml` immediately
    /// without restarting the audio engine.
    pub fn save_config_now(&mut self) -> Result<(), EngineError> {
        let next = self.config.clone();
        self.persist_metadata_only(next)
    }

    /// Updates desktop window bounds in memory and schedules debounced save (ADR 0072).
    /// When `config.toml` does not yet exist on disk, keeps bounds in memory only so
    /// passive window placement never creates `config.toml` (root ADR 0218).
    pub fn set_window_bounds(
        &mut self,
        bounds: voxid::config::WindowBoundsConfig,
    ) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        if self.mode != RuntimeMode::WasmInProcess && !self.config_path.exists() {
            self.config.window_bounds = Some(bounds);
            self.sync_runtime_config();
            return Ok(());
        }
        let mut core = self.take_core();
        #[cfg(not(target_family = "wasm"))]
        let mut became_dirty = false;
        #[cfg(not(target_family = "wasm"))]
        let mut adapter = platform::NativeBridgePlatformAdapter::default()
            .with_dirty_hook(|_| became_dirty = true);
        #[cfg(target_family = "wasm")]
        let mut adapter = platform::wasm::WasmBridgePlatformAdapter;
        core.set_window_bounds_with(&mut adapter, bounds);
        drop(adapter);
        self.restore_core(core);
        #[cfg(not(target_family = "wasm"))]
        if became_dirty {
            self.last_dirty_at = Some(Instant::now());
        }
        Ok(())
    }

    /// Updates `config.ui_layout` (clamped) and schedules async persistence via `pending_save` (ADR 0060, ADR 0094).
    pub fn set_ui_layout(&mut self, layout: UiLayoutConfig) {
        let clamped = layout.clamped();
        if self.config.ui_layout == clamped {
            return;
        }
        self.config.ui_layout = clamped;
        self.mark_dirty();
    }

    /// Updates a group's `collapsed` state in memory and schedules debounced save (ADR 0094).
    pub fn set_group_collapsed(&mut self, id: GroupId, collapsed: bool) -> Result<(), EngineError> {
        let Some(grp) = self.config.groups.get_mut(id.0 as usize) else {
            return Err(EngineError::InvalidConfig(format!(
                "group index {} out of range",
                id.0
            )));
        };
        if grp.collapsed == collapsed {
            return Ok(());
        }
        grp.collapsed = collapsed;
        self.mark_dirty();
        Ok(())
    }

    /// Returns whether there are unsaved configuration changes queued in `pending_save`.
    #[must_use]
    pub const fn has_pending_save(&self) -> bool {
        self.pending_save
    }

    pub(super) fn persist_metadata_only(&mut self, next: VoxidConfig) -> Result<(), EngineError> {
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let norm = next.normalized();
        #[cfg(not(target_family = "wasm"))]
        {
            self.save_config_and_record(&norm)?;
        }
        self.config = norm;
        self.sync_runtime_config();
        self.pending_save = false;
        #[cfg(not(target_family = "wasm"))]
        {
            self.last_dirty_at = None;
        }
        Ok(())
    }

    pub(super) fn mark_dirty(&mut self) {
        self.sync_runtime_config();
        self.pending_save = true;
        #[cfg(not(target_family = "wasm"))]
        {
            self.last_dirty_at = Some(Instant::now());
        }
    }
}
