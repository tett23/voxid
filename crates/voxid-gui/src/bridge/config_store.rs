//! `config_store` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;
use voxid::config_merge::merge_unsaved;
#[cfg(not(target_family = "wasm"))]
use voxid::fs::ConfigLock;
#[cfg(not(target_family = "wasm"))]
use voxid::player::migrate::PlayerMigration;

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

fn parse_valid_config(text: &str) -> Option<VoxidConfig> {
    let config = VoxidConfig::from_toml_str(text).ok()?;
    config.validate().is_ok().then(|| config.normalized())
}

/// What a save writes, given the text found in `config.toml` just before (root ADR 0241).
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq)]
pub(in crate::bridge) enum SavePlan {
    /// The file is absent or holds the text that the GUI last wrote or took in.
    Own(VoxidConfig),
    /// Another program changed the file: its changes with the GUI edits on top.
    Merged {
        config: VoxidConfig,
        dropped_keys: Vec<String>,
        /// The file already says the same, so it is left as it is.
        in_file: bool,
    },
    /// The file is not a valid configuration.
    OverInvalid(VoxidConfig),
}

/// How long a save waits on the UI thread for another writer of `config.toml` (root ADR 0247).
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) const SAVE_LOCK_WAIT: Duration = Duration::from_millis(250);

/// How long the last save waits before it writes without the lock (root ADR 0247).
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) const SHUTDOWN_LOCK_WAIT: Duration = Duration::from_secs(1);

/// A finished write of `config.toml`.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq)]
pub(in crate::bridge) struct SavedConfig {
    /// Content of the file.
    pub(in crate::bridge) config: VoxidConfig,
    /// `false` when the file already had that content.
    written: bool,
    /// Dropped keys of a merge with external changes, which the GUI still has to take in.
    pub(in crate::bridge) merged: Option<Vec<String>>,
}

/// Reads `config.toml` and decides what saving `cfg` writes. `last_written_toml` is the text
/// that `cfg` was edited from.
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) fn plan_save(
    config_path: &Path,
    cfg: &VoxidConfig,
    last_written_toml: Option<&str>,
) -> Result<SavePlan, EngineError> {
    let text = match std::fs::read_to_string(config_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SavePlan::Own(cfg.clone()));
        }
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
            return Ok(SavePlan::OverInvalid(cfg.clone()));
        }
        Err(err) => {
            return Err(EngineError::InvalidConfig(format!(
                "failed to read config.toml before saving: {err}"
            )));
        }
    };
    if last_written_toml == Some(text.as_str()) {
        return Ok(SavePlan::Own(cfg.clone()));
    }
    let Some(theirs) = parse_valid_config(&text) else {
        return Ok(SavePlan::OverInvalid(cfg.clone()));
    };
    // Without a base every value of the GUI counts as its own edit.
    let Some(base) = last_written_toml.and_then(parse_valid_config) else {
        return Ok(SavePlan::Own(cfg.clone()));
    };
    let outcome = merge_unsaved(&base, cfg, &theirs)
        .map_err(|err| EngineError::InvalidConfig(err.to_string()))?;
    Ok(SavePlan::Merged {
        in_file: outcome.config == theirs,
        config: outcome.config,
        dropped_keys: outcome.dropped_keys,
    })
}

/// Why a save did not happen.
#[derive(Debug)]
pub(in crate::bridge) enum SaveError {
    /// Another writer held the configuration lock for the whole wait (root ADR 0247).
    #[cfg(not(target_family = "wasm"))]
    Busy(EngineError),
    /// The items of the decks are still only in the files that would be written (root ADR 0262).
    #[cfg(not(target_family = "wasm"))]
    NotMoved(EngineError),
    Failed(EngineError),
}

impl From<EngineError> for SaveError {
    fn from(err: EngineError) -> Self {
        Self::Failed(err)
    }
}

impl From<SaveError> for EngineError {
    fn from(err: SaveError) -> Self {
        match err {
            #[cfg(not(target_family = "wasm"))]
            SaveError::Busy(err) | SaveError::NotMoved(err) => err,
            SaveError::Failed(err) => err,
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn not_moved(reason: impl std::fmt::Display) -> EngineError {
    EngineError::InvalidConfig(format!(
        "config.toml was not saved, because the audio files of the decks could not be moved to \
         player.toml: {reason}"
    ))
}

/// Whether `config.toml` is not valid, but the items are in `player.toml` already.
#[cfg(not(target_family = "wasm"))]
fn is_damaged_after_move(path: &Path) -> bool {
    let player = voxid::player::config::load_player_config(path);
    matches!(player, Ok(Some(_))) && std::fs::read(path).is_ok() && vfs::load_config(path).is_err()
}

/// Moves what an older version has left in `config.toml` or a profile to `player.toml`
/// (root ADR 0262). Nothing may be written when this fails, because that would lose the items.
/// Returns `None` when `config.toml` is not valid, which the save deals with.
#[cfg(not(target_family = "wasm"))]
fn move_items(
    lock: &ConfigLock,
    last_written_toml: &mut Option<String>,
) -> Result<Option<PlayerMigration>, EngineError> {
    let path = lock.config_path();
    let was_own = std::fs::read_to_string(path).ok() == *last_written_toml;
    let moved = match voxid::player::migrate::migrate(lock) {
        Ok(moved) => moved,
        Err(err) => {
            return if is_damaged_after_move(path) {
                Ok(None)
            } else {
                Err(not_moved(err))
            };
        }
    };
    if was_own && moved.has_moved {
        *last_written_toml = std::fs::read_to_string(path).ok();
    }
    Ok(Some(moved))
}

/// Takes the lock for the last save of a GUI that closes, and moves the items first. Goes on
/// without the lock when another program keeps it, unless there is something to move.
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) fn lock_for_last_save(
    config_path: &Path,
    last_written_toml: &mut Option<String>,
) -> Result<ConfigLock, EngineError> {
    match ConfigLock::acquire(config_path, SHUTDOWN_LOCK_WAIT) {
        Ok(lock) => {
            if let Some(moved) = move_items(&lock, last_written_toml)? {
                for notice in moved.notices() {
                    eprintln!("voxid-gui: {notice}");
                }
            }
            Ok(lock)
        }
        Err(busy @ vfs::FsError::ConfigBusy { .. }) => {
            if !is_damaged_after_move(config_path)
                && !voxid::player::migrate::is_moved(config_path).map_err(not_moved)?
            {
                return Err(not_moved(busy));
            }
            ConfigLock::acquire_or_unlocked(config_path, Duration::ZERO)
                .map_err(|err| EngineError::InvalidConfig(err.to_string()))
        }
        Err(err) => Err(EngineError::InvalidConfig(err.to_string())),
    }
}

/// Writes `plan`, which was made under the same `lock`, to `config.toml`. `last_written_toml`
/// keeps its text after a merge, so that the next reload still brings the external changes to the
/// GUI and the daemon.
#[cfg(not(target_family = "wasm"))]
pub(in crate::bridge) fn write_save_plan(
    lock: &ConfigLock,
    plan: SavePlan,
    last_written_toml: &mut Option<String>,
    config_save_count: &mut u64,
) -> Result<SavedConfig, EngineError> {
    let (config, merged) = match plan {
        SavePlan::Merged {
            config,
            dropped_keys,
            in_file: true,
        } => {
            return Ok(SavedConfig {
                config,
                written: false,
                merged: Some(dropped_keys),
            });
        }
        SavePlan::Merged {
            config,
            dropped_keys,
            in_file: false,
        } => (config, Some(dropped_keys)),
        SavePlan::Own(config) | SavePlan::OverInvalid(config) => (config, None),
    };
    lock.save_config(&config)
        .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
    if merged.is_none()
        && let Ok(toml_str) = config.to_toml_string()
    {
        *last_written_toml = Some(toml_str);
    }
    *config_save_count = config_save_count.saturating_add(1);
    Ok(SavedConfig {
        config,
        written: true,
        merged,
    })
}

/// Writes `plan` and brings the file of the active configuration profile up to date.
#[cfg(not(target_family = "wasm"))]
pub(super) fn save_plan_and_record_parts(
    lock: &ConfigLock,
    plan: SavePlan,
    config_profiles: &mut Vec<ConfigProfile>,
    last_written_toml: &mut Option<String>,
    config_save_count: &mut u64,
) -> Result<SavedConfig, EngineError> {
    let saved = write_save_plan(lock, plan, last_written_toml, config_save_count)?;
    let cfg = &saved.config;
    if saved.written
        && let Some(ref active_cp_id) = cfg.active_config_profile
    {
        let existing = vfs::load_config_profile(lock.config_path(), active_cp_id).ok();
        let (name, description, include_audio) = match existing {
            Some(ref cp) => (cp.name.clone(), cp.description.clone(), cp.audio.is_some()),
            // It may hold items that nobody could read yet (root ADR 0262).
            None if vfs::config_profile_path(lock.config_path(), active_cp_id)
                .is_ok_and(|path| path.exists()) =>
            {
                return Ok(saved);
            }
            None => (active_cp_id.clone(), None, false),
        };
        let updated =
            ConfigProfile::from_config(active_cp_id, name, description, include_audio, cfg);
        vfs::save_config_profile(lock, &updated)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        if let Some(slot) = config_profiles.iter_mut().find(|p| p.id == *active_cp_id) {
            *slot = updated;
        } else {
            config_profiles.push(updated);
            config_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        }
    }
    Ok(saved)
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

    /// Takes the lock for one save, from its [`Self::plan_save`] to its write. It must be dropped
    /// before the next save or request to the daemon (root ADR 0247).
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn lock_config(&mut self) -> Result<ConfigLock, SaveError> {
        self.lock_config_within(SAVE_LOCK_WAIT)
    }

    #[cfg(not(target_family = "wasm"))]
    fn lock_config_within(&mut self, wait: Duration) -> Result<ConfigLock, SaveError> {
        let lock = ConfigLock::acquire(&self.config_path, wait).map_err(|err| {
            let message = EngineError::InvalidConfig(err.to_string());
            match err {
                vfs::FsError::ConfigBusy { .. } => SaveError::Busy(message),
                _ => SaveError::Failed(message),
            }
        })?;
        let moved = move_items(&lock, &mut self.last_written_toml).map_err(SaveError::NotMoved)?;
        if let Some(moved) = moved {
            self.notices.extend(moved.notices());
            if (moved.has_moved || !moved.added_profiles.is_empty())
                && let Some(player) = &mut self.player
            {
                player.read_again();
            }
        }
        Ok(lock)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn save_config_and_record(
        &mut self,
        cfg: &VoxidConfig,
    ) -> Result<VoxidConfig, EngineError> {
        let lock = self.lock_config()?;
        let plan = self.plan_save(cfg)?;
        self.save_plan_and_record(&lock, plan)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn plan_save(&self, cfg: &VoxidConfig) -> Result<SavePlan, EngineError> {
        plan_save(&self.config_path, cfg, self.last_written_toml.as_deref())
    }

    #[cfg(not(target_family = "wasm"))]
    fn save_plan_and_record(
        &mut self,
        lock: &ConfigLock,
        plan: SavePlan,
    ) -> Result<VoxidConfig, EngineError> {
        let saved = save_plan_and_record_parts(
            lock,
            plan,
            &mut self.config_profiles,
            &mut self.last_written_toml,
            &mut self.config_save_count,
        )?;
        self.finish_save(&saved);
        Ok(saved.config)
    }

    /// Sends the daemon what a save has just put in the file. A `ReloadConfig` would not do: the
    /// daemon takes the values of this GUI in the file for an external change, and keeps an older
    /// unsaved value of its own over them (root ADR 0241 section 4).
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn commit_saved_config(&mut self, saved: VoxidConfig) -> Result<(), EngineError> {
        let commit = IpcRequest::CommitConfig {
            config: Box::new(saved),
        };
        if let IpcResponse::Error { message, .. } = self.send_attached_request(&commit)? {
            return Err(EngineError::Ipc(message));
        }
        self.unsettled = None;
        if let Ok(IpcResponse::Status(status)) = self.send_attached_request(&IpcRequest::Status) {
            self.config_revision = status.config_revision;
        }
        // The daemon may rebuild its I/O for the change (ADR 0111, root ADR 0226).
        let _ = self.refresh_io_diagnostics();
        Ok(())
    }

    /// Runs after every write of a [`SavePlan`]. Schedules taking in the external changes that the
    /// save merged (root ADR 0241).
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn finish_save(&mut self, saved: &SavedConfig) {
        self.sent_before_busy = None;
        if let Some(dropped_keys) = &saved.merged {
            self.pending_config_reload_at = Some(Instant::now());
            self.announce_dropped_edits(dropped_keys);
        }
    }

    pub(super) fn announce_dropped_edits(&mut self, dropped_keys: &[String]) {
        if !dropped_keys.is_empty() {
            self.notices.push(format!(
                "config.toml was changed by another program; unsaved edits that no longer fit were dropped: {}",
                dropped_keys.join(", ")
            ));
        }
    }

    /// Sends `cfg` to the daemon when its configuration differs, as with a layout edit, which
    /// no command carries (root ADR 0241). The save goes on when this fails.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn send_unsent_edits(&mut self, cfg: &VoxidConfig) {
        if self.mode != RuntimeMode::AttachedClient || !self.daemon_lifecycle_state.is_connected() {
            return;
        }
        // The daemon has everything but the silences that it refused, which go out with the next
        // change (root ADR 0278).
        if self.unsettled.is_some() {
            return;
        }
        let Ok(IpcResponse::Config(remote)) = self.send_attached_request(&IpcRequest::GetConfig)
        else {
            return;
        };
        let norm = cfg.normalized();
        if remote.normalized() == norm {
            return;
        }
        let commit = IpcRequest::CommitConfig {
            config: Box::new(norm),
        };
        if let Ok(IpcResponse::Config(_)) = self.send_attached_request(&commit)
            && let Ok(IpcResponse::Status(st)) = self.send_attached_request(&IpcRequest::Status)
        {
            self.config_revision = st.config_revision;
        }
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
            // The daemon cannot take part before it is back.
            if matches!(
                self.daemon_lifecycle_state,
                crate::tray::DaemonLifecycleState::Restarting
            ) {
                return None;
            }
            // It would be laid over a configuration that the daemon may still refuse
            // (root ADR 0263).
            if self.is_background_commit_pending() {
                return None;
            }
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

    /// Parses and validates an externally modified `config.toml` string, and takes it in without
    /// writing back to disk. Unsaved edits stay on top of it (root ADR 0241).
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
        let base = self.last_written_config();
        let outcome = self.take_in_external_config(base.as_ref(), &next);
        if !matches!(outcome, ConfigReloadOutcome::Rejected(_)) {
            self.last_written_toml = Some(raw_text.to_string());
            if let Some(report) = migration {
                self.announce_migration(&report);
            }
        }
        outcome
    }

    /// Configuration in the text that the GUI wrote to or read from `config.toml` last.
    pub(super) fn last_written_config(&self) -> Option<VoxidConfig> {
        self.last_written_toml
            .as_deref()
            .and_then(parse_valid_config)
    }

    /// Takes in the valid configuration `theirs` of another program, with the unsaved edits made
    /// since `base` on top (root ADR 0241). Without `base`, unsaved edits keep all of the GUI
    /// configuration. Does not touch `config.toml`, so that a GUI without access to the file can
    /// use it with a configuration from the daemon.
    fn take_in_external_config(
        &mut self,
        base: Option<&VoxidConfig>,
        theirs: &VoxidConfig,
    ) -> ConfigReloadOutcome {
        let theirs = theirs.normalized();
        let current = self.config.normalized();
        #[cfg(not(target_family = "wasm"))]
        let had_unsaved = self.pending_save || self.unsettled.is_some();
        #[cfg(target_family = "wasm")]
        let had_unsaved = self.pending_save;
        #[cfg(not(target_family = "wasm"))]
        let dirty_at = self.last_dirty_at;
        let (target, dropped_keys) = match (had_unsaved, base) {
            (false, _) => (theirs.clone(), Vec::new()),
            (true, None) => (current.clone(), Vec::new()),
            (true, Some(base)) => match merge_unsaved(base, &current, &theirs) {
                Ok(outcome) => (outcome.config, outcome.dropped_keys),
                Err(err) => {
                    return ConfigReloadOutcome::Rejected(format!(
                        "failed to merge config.toml: {err}"
                    ));
                }
            },
        };

        // The daemon reloads the file by itself, which undoes the unsaved edits there. So they
        // are sent again even when the GUI configuration does not change.
        let reaches_engine = config_requires_audio_reload(&current, &target)
            || (had_unsaved && config_requires_audio_reload(&theirs, &target));
        if reaches_engine {
            if let Err(err) = self.apply_external_target(target, had_unsaved) {
                return ConfigReloadOutcome::Rejected(format!(
                    "failed to apply config.toml: {err}"
                ));
            }
        } else if current != target {
            self.config.set(target);
            self.sync_runtime_config();
        }

        let taken = self.config.normalized();
        self.pending_save = had_unsaved && taken != theirs;
        #[cfg(not(target_family = "wasm"))]
        {
            self.last_dirty_at = dirty_at.filter(|_| self.pending_save);
        }
        self.announce_dropped_edits(&dropped_keys);
        if !reaches_engine && taken == current {
            return ConfigReloadOutcome::Ignored;
        }
        ConfigReloadOutcome::Applied {
            ui_layout_changed: current.ui_layout != taken.ui_layout
                || current.se_queues != taken.se_queues,
        }
    }

    /// Brings the engine to `target`. Leaves the bridge as it was on failure.
    fn apply_external_target(
        &mut self,
        target: VoxidConfig,
        has_unsaved: bool,
    ) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        if self.runtime.is_none() {
            let config = self.config.clone();
            let revision = self.config_revision;
            let (pending_save, dirty_at) = (self.pending_save, self.last_dirty_at);
            let unsettled = self.unsettled.clone();
            let result = self.reload_daemon_and_commit(has_unsaved.then_some(target));
            if result.is_err() {
                self.config.set(config);
                // The next live edit then finds the newer revision of the daemon and resyncs.
                self.config_revision = revision;
                self.pending_save = pending_save;
                self.last_dirty_at = dirty_at;
                self.unsettled = unsettled;
            }
            return result;
        }
        let _ = has_unsaved;
        self.apply_structural_config_impl(target, false)
    }

    /// Lets the daemon read `config.toml`, takes over its configuration, and commits what
    /// `target` has on top of it.
    #[cfg(not(target_family = "wasm"))]
    fn reload_daemon_and_commit(&mut self, target: Option<VoxidConfig>) -> Result<(), EngineError> {
        if let IpcResponse::Error { message, .. } =
            self.send_attached_request(&IpcRequest::ReloadConfig)?
        {
            return Err(EngineError::Ipc(message));
        }
        let (config, revision) = self.fetch_daemon_config()?;
        self.config.set(config);
        self.config_revision = revision;
        self.unsettled = None;
        if let Some(target) = target {
            self.commit_now(target)?;
        }
        // The daemon may rebuild its I/O on reload (ADR 0111, root ADR 0226).
        let _ = self.refresh_io_diagnostics();
        Ok(())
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
            // The configuration is saved once, after the daemon has taken it (root ADR 0263).
            if self.is_background_commit_pending() {
                return Ok(());
            }
            // Saving sends the daemon the configuration of the GUI, which may lack an edit that the
            // daemon has carried out.
            if self.poll.is_daemon_config_unknown() && self.daemon_lifecycle_state.is_connected() {
                return Ok(());
            }
            if self.pending_save
                && let Some(dirty_at) = self.last_dirty_at
                && dirty_at.elapsed() >= SAVE_DEBOUNCE
            {
                // A hand edit may be unfinished; look again after the next interval.
                let postpone = |bridge: &mut Self| bridge.last_dirty_at = Some(Instant::now());
                let cfg = self.config.clone();
                match self.plan_save(&cfg)? {
                    SavePlan::OverInvalid(_) => {
                        postpone(self);
                        return Ok(());
                    }
                    SavePlan::Own(_) if self.sent_before_busy.as_ref() != Some(&cfg) => {
                        self.send_unsent_edits(&cfg);
                        self.sent_before_busy = Some(cfg.clone());
                    }
                    SavePlan::Own(_) | SavePlan::Merged { .. } => {}
                }
                let lock = match self.lock_config_within(Duration::ZERO) {
                    Ok(lock) => lock,
                    // The edits stay pending for the next call (root ADR 0247).
                    Err(SaveError::Busy(_)) => return Ok(()),
                    Err(SaveError::NotMoved(err)) => {
                        postpone(self);
                        return Err(err);
                    }
                    Err(SaveError::Failed(err)) => return Err(err),
                };
                let plan = self.plan_save(&cfg)?;
                if matches!(plan, SavePlan::OverInvalid(_)) {
                    postpone(self);
                    return Ok(());
                }
                self.save_plan_and_record(&lock, plan)?;
                self.pending_save = false;
                self.last_dirty_at = None;
            }
        }
        Ok(())
    }

    /// Immediately flushes any pending debounced save to `config.toml`. While a deck commit is
    /// pending, the save waits for its end (root ADR 0263).
    pub fn flush_pending_save(&mut self) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.pending_save && !self.is_background_commit_pending() {
                let cfg = self.config.clone();
                self.save_edits(&cfg)?;
                self.pending_save = false;
                self.last_dirty_at = None;
            }
        }
        Ok(())
    }

    /// Saves edits that no reload of the daemon follows, sending it what it does not have yet.
    #[cfg(not(target_family = "wasm"))]
    fn save_edits(&mut self, cfg: &VoxidConfig) -> Result<(), SaveError> {
        self.send_unsent_edits_of_save(cfg)?;
        let lock = self.lock_config()?;
        let plan = self.plan_save(cfg)?;
        self.save_plan_and_record(&lock, plan)?;
        Ok(())
    }

    /// The part of a save that asks the daemon, which must not happen under the lock
    /// (root ADR 0247). The save reads the file again when it has the lock.
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn send_unsent_edits_of_save(
        &mut self,
        cfg: &VoxidConfig,
    ) -> Result<(), EngineError> {
        if matches!(self.plan_save(cfg)?, SavePlan::Own(_)) {
            self.send_unsent_edits(cfg);
        }
        Ok(())
    }

    /// Persists the current in-memory configuration to `config.toml` immediately
    /// without restarting the audio engine. While another program changes the file, the
    /// configuration stays pending for the debounced save (root ADR 0247), as it does while the
    /// items of the decks cannot be moved (root ADR 0262).
    pub fn save_config_now(&mut self) -> Result<(), EngineError> {
        let next = self.config.clone();
        match self.persist(next) {
            #[cfg(not(target_family = "wasm"))]
            Err(SaveError::Busy(_)) => {
                self.mark_dirty();
                Ok(())
            }
            #[cfg(not(target_family = "wasm"))]
            Err(SaveError::NotMoved(err)) => {
                self.mark_dirty();
                Err(err)
            }
            result => Ok(result?),
        }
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
        Ok(self.persist(next)?)
    }

    fn persist(&mut self, next: VoxidConfig) -> Result<(), SaveError> {
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
        let norm = next.normalized();
        #[cfg(not(target_family = "wasm"))]
        if self.is_background_commit_pending() {
            return Ok(self.commit_daemon(norm)?);
        }
        #[cfg(not(target_family = "wasm"))]
        self.save_edits(&norm)?;
        self.config.set(norm);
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
