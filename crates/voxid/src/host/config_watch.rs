//! Watch state of `config.toml` and the active snapshot file
//! (docs/adr/0005-audio-engine-runtime-and-control-plane.md section 4).
//!
//! A front end sends an edit over IPC and saves `config.toml` itself, often seconds later
//! (ADR 0072), so the file can be older than the running configuration. The daemon
//! therefore looks at the file before every request: a save that says what the engine
//! already runs settles there, and cannot undo the edit that the request carries.
//!
//! When another program changes the file, [`UnsavedEdits`] lays the edits that are not in the
//! file yet over it, so that they do not fall back to the older value (root ADR 0241).
//!
//! One case still reloads an older file over a newer edit: a change the engine got only as
//! `SendCommand`, which `runtime.config()` does not record.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::config::VoxidConfig;
use crate::config_merge::{MergeOutcome, merge_unsaved};
use crate::engine::{
    AudioEngineRuntime, CommandRoom, EngineError, EngineReconciler, ReconcilePlan,
    commit_config_on_runtime,
};

use super::DaemonLogger;
use super::stop_items::StopsOverFile;

/// How long a changed file must rest before it is reloaded (ADR 0005 section 4).
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(50);

/// How long edits that no save has followed are kept. A front end that crashed before its save
/// must not override later edits of the file (root ADR 0241 section 4).
const UNSAVED_EDIT_LIFETIME: Duration = Duration::from_secs(60);

/// Modification times of the watched files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileStamps {
    config: Option<SystemTime>,
    snapshot_path: Option<PathBuf>,
    snapshot: Option<SystemTime>,
}

impl FileStamps {
    /// Runs `load` and returns its configuration with stamps that make every later save a change,
    /// also one while the daemon is still starting (root ADR 0260 I5).
    pub(super) fn around_load<E>(
        path: &Path,
        load: impl FnOnce() -> Result<VoxidConfig, E>,
    ) -> Result<(Self, VoxidConfig), E> {
        let config_stamp = file_mtime(path);
        let config = load()?;
        // Only the loaded configuration names the snapshot file.
        let stamps = Self {
            config: config_stamp,
            ..Self::read(path, &config)
        };
        Ok((stamps, config))
    }

    pub(super) fn read(path: &Path, config: &VoxidConfig) -> Self {
        let snapshot_path = config
            .active_snapshot
            .as_deref()
            .map(|id| snapshot_path(path, id));
        Self {
            config: file_mtime(path),
            snapshot: snapshot_path.as_deref().and_then(file_mtime),
            snapshot_path,
        }
    }

    /// Whether a watched file was saved after `earlier`. That an OBS scene selected another snapshot
    /// is no save, and must not bring the file back over the scene.
    fn is_save_after(&self, earlier: &Self) -> bool {
        self.config != earlier.config
            || (self.snapshot_path == earlier.snapshot_path && self.snapshot != earlier.snapshot)
    }
}

/// Modification time that a snapshot file had just before it was read.
#[derive(Debug)]
pub(super) struct SnapshotStamp {
    path: PathBuf,
    modified: Option<SystemTime>,
}

impl SnapshotStamp {
    pub(super) fn read(config_path: &Path, id: &str) -> Self {
        let path = snapshot_path(config_path, id);
        Self {
            modified: file_mtime(&path),
            path,
        }
    }
}

/// Last seen files and the reload they are waiting for. The caller supplies the time.
#[derive(Debug)]
pub(super) struct ConfigWatch {
    seen: FileStamps,
    reload_at: Option<Instant>,
    /// The room in the command queue when it was too little for the reload (root ADR 0287).
    refused_at: Option<CommandRoom>,
}

impl ConfigWatch {
    pub(super) const fn new(seen: FileStamps) -> Self {
        Self {
            seen,
            reload_at: None,
            refused_at: None,
        }
    }

    /// Records `stamps`. When they changed, `settle` compares the file with the engine:
    /// `true` means there is nothing left to reload, `false` schedules a reload.
    /// Returns whether the change settled. `settle` does not run for unchanged stamps.
    fn observe(&mut self, stamps: FileStamps, now: Instant, settle: impl FnOnce() -> bool) -> bool {
        let is_save = stamps.is_save_after(&self.seen);
        self.seen = stamps;
        if !is_save {
            return false;
        }
        let settled = settle();
        self.reload_at = (!settled).then(|| now + RELOAD_DEBOUNCE);
        self.refused_at = None;
        settled
    }

    /// An OBS scene was applied and may have selected the snapshot of `stamp`. A save of it since it
    /// was read is a change, although nobody has looked at the files yet.
    pub(super) fn snapshot_selected(
        &mut self,
        path: &Path,
        config: &VoxidConfig,
        stamp: &SnapshotStamp,
    ) {
        let is_selected = config
            .active_snapshot
            .as_deref()
            .is_some_and(|id| snapshot_path(path, id) == stamp.path);
        if is_selected && self.seen.snapshot_path.as_ref() != Some(&stamp.path) {
            self.seen.snapshot_path = Some(stamp.path.clone());
            self.seen.snapshot = stamp.modified;
        }
    }

    /// Whether the scheduled reload is due and may fit into a queue with `room`.
    pub(super) fn is_due(&self, now: Instant, room: CommandRoom) -> bool {
        self.reload_at.is_some_and(|deadline| now >= deadline)
            && room.is_worth_a_try_after(self.refused_at)
    }

    /// The reload did not fit into a queue with `room`, and waits for more.
    pub(super) const fn wait_for_room(&mut self, room: CommandRoom) {
        self.refused_at = Some(room);
    }

    pub(super) const fn cancel_reload(&mut self) {
        self.reload_at = None;
        self.refused_at = None;
    }

    /// When the loop has to run for the reload, unless something else has to happen first.
    pub(super) const fn wakes_at(&self) -> Option<Instant> {
        if self.refused_at.is_some() {
            return None;
        }
        self.reload_at
    }

    pub(super) const fn reload_at(&self) -> Option<Instant> {
        self.reload_at
    }
}

/// What the running configuration has and `config.toml` does not: the edits that arrived over IPC
/// since the file was read (root ADR 0241 section 4). The caller supplies the time.
#[derive(Debug)]
pub(super) struct UnsavedEdits {
    /// The configuration in the file when it was last read.
    base: VoxidConfig,
    /// The active profile in that file. An OBS scene can change the one in `base`.
    file_profile: Option<String>,
    last_client_edit_at: Option<Instant>,
    /// What the next file must not undo (root ADR 0287).
    pub(super) stopped: StopsOverFile,
    /// The configuration after a file was taken in, until [`Self::take_config_after_file`].
    config_after_file: Option<VoxidConfig>,
}

impl UnsavedEdits {
    pub(super) fn new(file: VoxidConfig) -> Self {
        Self {
            file_profile: file.active_config_profile.clone(),
            base: file,
            last_client_edit_at: None,
            stopped: StopsOverFile::default(),
            config_after_file: None,
        }
    }

    pub(super) const fn note_client_edit(&mut self, now: Instant) {
        self.last_client_edit_at = Some(now);
    }

    /// Keeps what an OBS scene changed from `before` to `after` out of the unsaved edits, so that
    /// the next change of the file brings its values back.
    pub(super) fn exclude_scene_change(
        &mut self,
        before: &VoxidConfig,
        after: &VoxidConfig,
    ) -> Result<(), EngineError> {
        self.base = merge_unsaved(before, after, &self.base)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?
            .config;
        Ok(())
    }

    /// Lays the unsaved edits in `running` over `file`, and what was stopped while it waited.
    pub(super) fn merge_into(
        &self,
        file: &VoxidConfig,
        running: &VoxidConfig,
        now: Instant,
    ) -> Result<MergeOutcome, EngineError> {
        let mut merged = self.merge_edits_into(file, running, now)?;
        self.stopped.lay_over(&mut merged.config);
        Ok(merged)
    }

    fn merge_edits_into(
        &self,
        file: &VoxidConfig,
        running: &VoxidConfig,
        now: Instant,
    ) -> Result<MergeOutcome, EngineError> {
        let are_recent = self
            .last_client_edit_at
            .is_some_and(|at| now.saturating_duration_since(at) <= UNSAVED_EDIT_LIFETIME);
        if !are_recent {
            return Ok(MergeOutcome {
                config: file.clone(),
                dropped_keys: Vec::new(),
            });
        }
        // Returning from the profile that a scene selected is not a switch in the file, which
        // would replace the unsaved edits too.
        let is_scene_profile = file.active_config_profile == self.file_profile
            && running.active_config_profile == self.base.active_config_profile;
        let with_profile = |cfg: &VoxidConfig| {
            let mut cfg = cfg.clone();
            if is_scene_profile {
                cfg.active_config_profile.clone_from(&self.file_profile);
            }
            cfg
        };
        merge_unsaved(&with_profile(&self.base), &with_profile(running), file)
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))
    }

    /// Records that the `running` configuration now contains `file`.
    pub(super) fn file_taken_in(&mut self, file: VoxidConfig, running: &VoxidConfig) {
        self.file_profile.clone_from(&file.active_config_profile);
        self.base = file;
        self.stopped.lay_over_without_edits(&mut self.base);
        self.stopped.clear();
        self.config_after_file = Some(running.clone());
    }

    /// Returns the configuration right after the last file was taken in, once.
    pub(super) const fn take_config_after_file(&mut self) -> Option<VoxidConfig> {
        self.config_after_file.take()
    }

    /// The configuration in the file. Only a scene makes it differ, or a command that stopped
    /// something while the file waited.
    pub(super) const fn file(&self) -> &VoxidConfig {
        &self.base
    }
}

/// Checks the watched files, and takes over a file that needs no engine change.
/// Returns whether it did. Call it before each request is applied.
pub(super) fn observe_config_files(
    path: &Path,
    watch: &mut ConfigWatch,
    runtime: &mut AudioEngineRuntime,
    edits: &mut UnsavedEdits,
    logger: &mut DaemonLogger,
    now: Instant,
) -> bool {
    let stamps = FileStamps::read(path, runtime.config());
    watch.observe(stamps, now, || {
        adopt_equivalent_file(path, runtime, edits, logger, now)
    })
}

/// Takes over fields that the engine does not act on (UI layout, logging). Leaves the
/// runtime alone and returns `false` when the file is invalid or needs an engine change.
fn adopt_equivalent_file(
    path: &Path,
    runtime: &mut AudioEngineRuntime,
    edits: &mut UnsavedEdits,
    logger: &mut DaemonLogger,
    now: Instant,
) -> bool {
    let Some(file) = fs::read_to_string(path)
        .ok()
        .and_then(|text| VoxidConfig::from_toml_str(&text).ok())
    else {
        return false;
    };
    let Ok(merged) = edits.merge_into(&file, runtime.config(), now) else {
        return false;
    };
    if !matches!(
        EngineReconciler::diff(runtime.config(), &merged.config),
        Ok(ReconcilePlan::NoOp)
    ) || commit_config_on_runtime(runtime, merged.config, None).is_err()
    {
        return false;
    }
    edits.file_taken_in(file, runtime.config());
    log_dropped_edits(logger, &merged.dropped_keys);
    logger.sync_from_config(runtime.config());
    true
}

pub(super) fn log_dropped_edits(logger: &mut DaemonLogger, dropped_keys: &[String]) {
    if !dropped_keys.is_empty() {
        logger.warn(
            "hot_reload",
            &format!(
                "config.toml was changed by another program; unsaved edits that no longer fit were dropped: {}",
                dropped_keys.join(", ")
            ),
        );
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn snapshot_path(config_path: &Path, id: &str) -> PathBuf {
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    parent.join("snapshots").join(format!("{id}.toml"))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use std::sync::atomic::AtomicBool;

    use super::super::dispatch::{
        DaemonTelemetryContext, handle_daemon_obs_event, handle_ipc_request,
    };
    use super::super::preview::PreviewHost;
    use super::super::waiting::{Host as LoopHost, Waiting};
    use super::*;
    use crate::config::{InputDevice, MixerSend, ObsSceneBinding, OutputDevice, SendTap};
    use crate::engine::{
        EngineCommand, IpcRequest, IpcResponse, LiveCommitPayload, ObsInboundEvent, RuntimeMode,
        TelemetryHistoryBuffer,
    };
    use crate::mixer::InputId;

    /// A daemon without its loop: the test decides what happens and when.
    struct Host {
        dir: PathBuf,
        path: PathBuf,
        watch: ConfigWatch,
        runtime: AudioEngineRuntime,
        edits: UnsavedEdits,
        waiting: Waiting,
        logger: DaemonLogger,
        saves: u64,
        now: Instant,
    }

    impl Host {
        fn new(label: &str) -> Self {
            let mut cfg = VoxidConfig::default();
            cfg.inputs.push(InputDevice::new("mic", "Mic"));
            cfg.outputs.push(OutputDevice::new("main", "Main"));
            Self::with_config(label, cfg)
        }

        /// Two inputs that both sound on `main`.
        fn with_two_inputs(label: &str) -> Self {
            Self::with_config(label, two_inputs())
        }

        fn with_config(label: &str, cfg: VoxidConfig) -> Self {
            let dir = std::env::temp_dir().join(format!("vx-watch-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.toml");
            crate::fs::save_config(&path, &cfg).unwrap();
            let runtime =
                AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
                    .unwrap();
            let logger = DaemonLogger::open(&cfg, Some(&dir.join("logs")));
            let watch = ConfigWatch::new(FileStamps::read(&path, runtime.config()));
            let edits = UnsavedEdits::new(runtime.config().clone());
            Self {
                dir,
                path,
                watch,
                edits,
                runtime,
                waiting: Waiting::default(),
                logger,
                saves: 0,
                now: Instant::now(),
            }
        }

        fn with_gain(&self, gain_db: f32) -> VoxidConfig {
            let mut cfg = self.runtime.config().clone();
            cfg.inputs[0].gain_db = gain_db;
            cfg
        }

        /// Writes the file with a new mtime, whatever the resolution of the file system.
        fn write(&mut self, text: &str) {
            self.saves += 1;
            fs::write(&self.path, text).unwrap();
            fs::File::options()
                .write(true)
                .open(&self.path)
                .unwrap()
                .set_modified(SystemTime::now() + Duration::from_secs(self.saves))
                .unwrap();
        }

        fn save(&mut self, cfg: &VoxidConfig) {
            self.write(&cfg.to_toml_string().unwrap());
        }

        fn observe(&mut self) -> bool {
            observe_config_files(
                &self.path,
                &mut self.watch,
                &mut self.runtime,
                &mut self.edits,
                &mut self.logger,
                self.now,
            )
        }

        /// One IPC commit as the daemon handles it: look at the files, then apply.
        fn commit(&mut self, cfg: VoxidConfig) {
            self.observe();
            commit_config_on_runtime(&mut self.runtime, cfg, None).unwrap();
        }

        /// The end of a loop turn, `ms` later.
        fn turn_after(&mut self, ms: u64) {
            self.now += Duration::from_millis(ms);
            self.observe();
            self.waiting.run(
                &mut super::super::waiting::Host {
                    path: &self.path,
                    runtime: &mut self.runtime,
                    watch: &mut self.watch,
                    edits: &mut self.edits,
                    recent_io_warnings: &mut VecDeque::new(),
                    logger: &mut self.logger,
                },
                None,
                false,
                self.now,
            );
        }

        fn gain(&self) -> f32 {
            self.runtime.config().inputs[0].gain_db
        }

        /// One IPC request as the loop of the daemon handles it.
        fn request(&mut self, req: IpcRequest) -> IpcResponse {
            self.observe();
            let history = TelemetryHistoryBuffer::new(1, 1);
            handle_ipc_request(
                &self.path,
                &mut self.runtime,
                None,
                req,
                &AtomicBool::new(false),
                &DaemonTelemetryContext {
                    shm_name: None,
                    stream_shm: None,
                    history: &history,
                },
                &mut self.edits,
                self.now,
                &mut self.logger,
                &mut VecDeque::new(),
                crate::host::io_supervisor::IoReport::default(),
                &mut PreviewHost::new(),
            )
        }

        /// A request that the daemon accepts.
        fn accept(&mut self, req: IpcRequest) {
            let answer = self.request(req);
            assert!(
                !matches!(
                    answer,
                    IpcResponse::Error { .. } | IpcResponse::RevisionMismatch(_)
                ),
                "{answer:?}"
            );
        }

        /// The GUI moves the gain of `mic`: it reaches the daemon but not the file.
        fn live_gain(&mut self, gain_db: f32) {
            let id = InputId(self.index("mic") as u32);
            self.accept(IpcRequest::LiveCommit(LiveCommitPayload {
                expected_revision: self.runtime.config_revision(),
                commands: vec![EngineCommand::SetInputGainDb { id, gain_db }],
                input_driver_toggles: Vec::new(),
                output_driver_toggles: Vec::new(),
            }));
        }

        fn index(&self, id: &str) -> usize {
            let inputs = &self.runtime.config().inputs;
            inputs.iter().position(|input| input.id == id).unwrap()
        }

        fn input(&self, id: &str) -> &InputDevice {
            &self.runtime.config().inputs[self.index(id)]
        }

        /// Changes the file as another program does: read, edit, save.
        fn external_edit(&mut self, edit: impl FnOnce(&mut VoxidConfig)) {
            let mut cfg = self.file();
            edit(&mut cfg);
            self.save(&cfg);
        }

        fn file(&self) -> VoxidConfig {
            VoxidConfig::from_toml_str(&fs::read_to_string(&self.path).unwrap()).unwrap()
        }

        fn obs_event(&mut self, event: ObsInboundEvent) {
            handle_daemon_obs_event(
                &mut LoopHost {
                    path: &self.path,
                    runtime: &mut self.runtime,
                    watch: &mut self.watch,
                    edits: &mut self.edits,
                    recent_io_warnings: &mut VecDeque::new(),
                    logger: &mut self.logger,
                },
                None,
                event,
                &mut self.waiting,
            );
        }

        /// The gain that the engine applies to `id` now, in dB, relative to a gain of 0 dB.
        fn heard_db(&mut self, id: &str) -> f32 {
            const FRAMES: usize = 128;
            let index = self.index(id);
            let mut inputs = vec![vec![[0.0_f32; 2]; FRAMES]; self.runtime.config().inputs.len()];
            inputs[index] = vec![[0.25; 2]; FRAMES];
            let inputs: Vec<&[[f32; 2]]> = inputs.iter().map(Vec::as_slice).collect();
            let mut output = [[0.0_f32; 2]; FRAMES];
            let mut monitor = [[0.0_f32; 2]; FRAMES];
            // Long enough for the gain ramps to end.
            for _ in 0..400 {
                self.runtime
                    .process_block(&inputs, &mut [&mut output], &mut monitor, FRAMES);
            }
            20.0 * (output[FRAMES - 1][0].abs() / 0.25).log10()
        }

        /// Runs loop turns past the reload deadline. `mic` has to keep `gain_db` in every one.
        fn turns_keep_gain(&mut self, gain_db: f32) {
            for ms in [0, 10, 39, 1, 50] {
                self.turn_after(ms);
                self.assert_gain(gain_db);
            }
        }

        /// The configuration and the sound of `mic` agree on `gain_db`.
        fn assert_gain(&mut self, gain_db: f32) {
            assert_eq!(self.input("mic").gain_db, gain_db);
            let heard = self.heard_db("mic");
            assert!((heard - gain_db).abs() < 0.1, "heard {heard} dB");
        }
    }

    fn two_inputs() -> VoxidConfig {
        let mut cfg = VoxidConfig::default();
        for id in ["mic", "line"] {
            cfg.inputs.push(InputDevice::new(id, id));
            cfg.sends.push(MixerSend {
                input_id: id.to_string(),
                output_id: "main".to_string(),
                level_db: 0.0,
                tap: SendTap::PostFader,
                enabled: true,
            });
        }
        cfg.outputs.push(OutputDevice::new("main", "Main"));
        cfg.normalized()
    }

    fn input_mut<'a>(cfg: &'a mut VoxidConfig, id: &str) -> &'a mut InputDevice {
        cfg.inputs.iter_mut().find(|input| input.id == id).unwrap()
    }

    impl Drop for Host {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn adr0162_i5_saved_edit_does_not_undo_the_next_ipc_edit() {
        let mut host = Host::new("stale");
        let a = host.with_gain(-3.0);
        host.commit(a.clone());
        host.save(&a);
        host.commit(host.with_gain(-6.0));
        host.turn_after(0);
        host.turn_after(50);
        assert_eq!(host.gain(), -6.0);
    }

    #[test]
    fn adr0162_i5_edit_between_two_saves_survives_the_reload_deadline() {
        let mut host = Host::new("two-saves");
        let a = host.with_gain(-3.0);
        host.commit(a.clone());
        host.save(&a);
        // The loop sees the save before the next edit arrives, as with a slow second click.
        host.turn_after(10);
        let b = host.with_gain(-6.0);
        host.commit(b.clone());
        host.turn_after(50);
        assert_eq!(host.gain(), -6.0);
        host.save(&b);
        host.turn_after(50);
        host.turn_after(50);
        assert_eq!(host.gain(), -6.0);
    }

    /// Starts a daemon during whose start `config.toml` is saved with `saved_gain_db`.
    fn gain_after_start(label: &str, saved_gain_db: Option<f32>) -> (f32, bool) {
        let mut host = Host::new(label);
        host.save(&host.with_gain(0.0));
        let path = host.path.clone();
        let (stamps, loaded) = FileStamps::around_load(&path, || {
            let loaded = host.file();
            if let Some(gain_db) = saved_gain_db {
                host.save(&host.with_gain(gain_db));
            }
            Ok::<_, EngineError>(loaded)
        })
        .unwrap();
        commit_config_on_runtime(&mut host.runtime, loaded.clone(), None).unwrap();
        host.edits = UnsavedEdits::new(loaded);
        host.watch = ConfigWatch::new(stamps);
        host.turn_after(0);
        let is_reload_planned = host.watch.reload_at().is_some();
        host.turn_after(50);
        assert_eq!(host.watch.reload_at(), None);
        (host.gain(), is_reload_planned)
    }

    #[test]
    fn adr0260_i5_config_saved_during_the_start_is_read_once() {
        assert_eq!(gain_after_start("start-same", None), (0.0, false));
        assert_eq!(gain_after_start("start-saved", Some(-9.0)), (-9.0, true));
    }

    #[test]
    fn adr0005_a3_external_edit_is_applied_after_50_ms() {
        let mut host = Host::new("external");
        let edited = host.with_gain(-9.0);
        host.save(&edited);
        host.turn_after(0);
        host.turn_after(49);
        assert_eq!(host.gain(), 0.0);
        host.turn_after(1);
        assert_eq!(host.gain(), -9.0);
    }

    #[test]
    fn adr0005_a3_invalid_toml_is_ignored_and_a_later_edit_is_applied() {
        let mut host = Host::new("invalid");
        host.write("inputs = [");
        host.turn_after(0);
        host.turn_after(50);
        assert_eq!(host.gain(), 0.0);
        let edited = host.with_gain(-9.0);
        host.save(&edited);
        host.turn_after(0);
        host.turn_after(50);
        assert_eq!(host.gain(), -9.0);
    }

    #[test]
    fn adr0005_a3_file_without_engine_change_is_taken_over_at_once() {
        let mut host = Host::new("ui-only");
        let mut edited = host.runtime.config().clone();
        edited.logging.max_files += 1;
        host.save(&edited);
        assert!(host.observe());
        assert_eq!(host.watch.reload_at(), None);
        assert_eq!(host.runtime.config().logging, edited.logging);
    }

    #[test]
    fn adr0005_a3_unchanged_files_are_not_read() {
        let host = Host::new("unchanged");
        let stamps = FileStamps::read(&host.path, host.runtime.config());
        let mut watch = ConfigWatch::new(stamps.clone());
        assert!(!watch.observe(stamps, host.now, || panic!("read an unchanged file")));
        assert_eq!(watch.reload_at(), None);
    }

    #[test]
    fn adr0241_i6_live_gain_stays_when_another_item_changes_in_the_file() {
        let mut host = Host::with_two_inputs("other-item");
        host.assert_gain(0.0);
        host.live_gain(-12.0);
        host.assert_gain(-12.0);

        host.external_edit(|cfg| input_mut(cfg, "line").gain_db = -3.0);
        host.turns_keep_gain(-12.0);
        assert_eq!(host.input("line").gain_db, -3.0);
        assert!((host.heard_db("line") + 3.0).abs() < 0.1);

        // A second change still knows which value is not in the file.
        host.external_edit(|cfg| input_mut(cfg, "line").mute = true);
        host.turns_keep_gain(-12.0);
        assert!(host.input("line").mute);
    }

    #[test]
    fn adr0241_i6_committed_config_stays_when_another_item_changes_in_the_file() {
        let mut host = Host::with_two_inputs("commit");
        let mut edited = host.runtime.config().clone();
        input_mut(&mut edited, "mic").gain_db = -12.0;
        edited.ui_layout.show_bottom_deck = !edited.ui_layout.show_bottom_deck;
        host.accept(IpcRequest::CommitConfig {
            config: Box::new(edited.clone()),
        });

        host.external_edit(|cfg| input_mut(cfg, "line").mute = true);
        host.turns_keep_gain(-12.0);
        assert_eq!(host.runtime.config().ui_layout, edited.ui_layout);
        assert!(host.input("line").mute);
    }

    #[test]
    fn adr0241_i6_live_gain_stays_when_the_stream_is_rebuilt() {
        let mut host = Host::with_two_inputs("rebuild");
        host.live_gain(-12.0);
        host.external_edit(|cfg| cfg.audio.sample_rate = 44_100);
        host.turns_keep_gain(-12.0);
        assert_eq!(host.runtime.config().audio.sample_rate, 44_100);
    }

    #[test]
    fn adr0241_i6_reload_requests_keep_the_live_gain() {
        let mut host = Host::with_two_inputs("reload-request");
        host.live_gain(-12.0);
        host.external_edit(|cfg| input_mut(cfg, "line").gain_db = -3.0);
        host.accept(IpcRequest::ReloadConfig);
        host.turns_keep_gain(-12.0);
        assert_eq!(host.input("line").gain_db, -3.0);
    }

    #[test]
    fn adr0241_i6_both_sides_changed_the_gain_and_the_client_wins() {
        let mut host = Host::with_two_inputs("same-item");
        host.live_gain(-12.0);
        host.external_edit(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        host.turns_keep_gain(-12.0);
    }

    #[test]
    fn adr0241_i6_saved_gain_gives_way_to_a_later_external_gain() {
        let mut host = Host::with_two_inputs("saved");
        host.live_gain(-12.0);
        let saved = host.runtime.config().clone();
        host.save(&saved);
        host.turns_keep_gain(-12.0);
        host.external_edit(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        host.turn_after(0);
        host.turn_after(50);
        host.assert_gain(-3.0);
    }

    #[test]
    fn adr0241_i6_unsaved_edits_last_exactly_60_seconds() {
        for (waited_ms, expected) in [(60_000, -12.0), (60_001, 0.0)] {
            let mut host = Host::with_two_inputs(&format!("age-{waited_ms}"));
            host.live_gain(-12.0);
            host.external_edit(|cfg| input_mut(cfg, "line").gain_db = -3.0);
            host.now += Duration::from_millis(waited_ms);
            host.accept(IpcRequest::ReloadConfig);
            host.assert_gain(expected);
            assert_eq!(host.input("line").gain_db, -3.0);
        }
    }

    #[test]
    fn adr0241_i6_invalid_file_leaves_the_live_gain_and_the_next_one_is_merged() {
        let mut host = Host::with_two_inputs("invalid-file");
        let valid = host.file();
        host.live_gain(-12.0);
        host.write("inputs = [");
        host.turns_keep_gain(-12.0);
        let mut next = valid;
        input_mut(&mut next, "line").gain_db = -3.0;
        host.save(&next);
        host.turns_keep_gain(-12.0);
        assert_eq!(host.input("line").gain_db, -3.0);
    }

    #[test]
    fn adr0241_i6_scene_values_return_to_the_file_and_the_live_gain_stays() {
        let mut cfg = two_inputs();
        cfg.obs_websocket.scene_bindings.push(ObsSceneBinding {
            scene_name: "Live".to_string(),
            config_profile_id: Some("live".to_string()),
            snapshot_id: None,
            profile_id: None,
        });
        let mut host = Host::with_config("scene", cfg);
        host.live_gain(-12.0);
        let mut scene = host.runtime.config().clone();
        input_mut(&mut scene, "line").gain_db = -20.0;
        crate::fs::save_config_profile(
            &crate::fs::ConfigLock::acquire(&host.path, Duration::ZERO).unwrap(),
            &crate::config::ConfigProfile::from_config("live", "Live", None, false, &scene),
        )
        .unwrap();

        host.obs_event(ObsInboundEvent::ProgramSceneChanged {
            scene_name: "Live".to_string(),
        });
        assert_eq!(host.input("line").gain_db, -20.0);
        host.assert_gain(-12.0);

        host.external_edit(|cfg| input_mut(cfg, "line").mute = true);
        host.turns_keep_gain(-12.0);
        assert_eq!(host.input("line").gain_db, 0.0);
        assert!(host.input("line").mute);
    }

    #[test]
    fn adr0241_i6_external_profile_switch_replaces_the_live_gain() {
        let mut host = Host::with_two_inputs("profile");
        host.live_gain(-12.0);
        host.external_edit(|cfg| {
            cfg.active_config_profile = Some("live".to_string());
            input_mut(cfg, "line").gain_db = -3.0;
        });
        host.turn_after(0);
        host.turn_after(50);
        host.assert_gain(0.0);
        assert_eq!(host.input("line").gain_db, -3.0);
    }

    #[test]
    fn adr0241_i6_cli_mute_of_another_input_keeps_the_live_gain() {
        let mut host = Host::with_two_inputs("cli-mute");
        host.live_gain(-12.0);
        host.external_edit(|cfg| input_mut(cfg, "line").mute = true);
        host.accept(IpcRequest::DevicesMute {
            id: "line".to_string(),
            kind: Some("input".to_string()),
            muted: true,
        });
        host.assert_gain(-12.0);
        host.turns_keep_gain(-12.0);
        assert!(host.input("line").mute);
        assert!(host.heard_db("line") < -100.0);
    }

    #[test]
    fn adr0241_i6_cli_gain_of_the_same_input_leaves_config_and_engine_on_one_value() {
        let mut host = Host::with_two_inputs("cli-same");
        host.live_gain(-12.0);
        host.external_edit(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        host.accept(IpcRequest::DevicesGain {
            id: "mic".to_string(),
            db: -3.0,
        });
        host.assert_gain(-12.0);
        host.turns_keep_gain(-12.0);
    }

    #[test]
    fn adr0241_i6_requested_value_that_is_not_in_the_file_is_an_unsaved_edit() {
        let mut host = Host::with_two_inputs("cli-unsaved");
        host.accept(IpcRequest::DevicesGain {
            id: "mic".to_string(),
            db: -12.0,
        });
        host.assert_gain(-12.0);
        host.external_edit(|cfg| input_mut(cfg, "line").gain_db = -3.0);
        host.turns_keep_gain(-12.0);
    }

    #[test]
    fn adr0241_i6_requested_value_applies_without_a_valid_file() {
        let mut host = Host::with_two_inputs("cli-no-file");
        fs::remove_file(&host.path).unwrap();
        host.accept(IpcRequest::DevicesGain {
            id: "mic".to_string(),
            db: -12.0,
        });
        host.turns_keep_gain(-12.0);
    }

    #[test]
    fn adr0241_i6_every_requested_value_reaches_the_config() {
        type Holds = fn(&VoxidConfig) -> bool;
        fn mic_of(cfg: &VoxidConfig) -> &InputDevice {
            cfg.inputs.iter().find(|input| input.id == "mic").unwrap()
        }
        let (mic, main) = (|| "mic".to_string(), || "main".to_string());
        let cases: Vec<(IpcRequest, Holds)> = vec![
            (
                IpcRequest::DevicesGain {
                    id: main(),
                    db: -4.0,
                },
                |c| c.outputs[0].gain_db == -4.0,
            ),
            (
                IpcRequest::DevicesPan {
                    id: mic(),
                    pan: 0.5,
                },
                |c| mic_of(c).pan == 0.5,
            ),
            (
                IpcRequest::DevicesMute {
                    id: main(),
                    kind: None,
                    muted: true,
                },
                |c| c.outputs[0].mute,
            ),
            (
                IpcRequest::DevicesSolo {
                    id: mic(),
                    solo: crate::config::InputSoloMode::Afl,
                },
                |c| mic_of(c).solo == crate::config::InputSoloMode::Afl,
            ),
            (
                IpcRequest::DevicesPhase {
                    id: mic(),
                    phase_invert: true,
                },
                |c| mic_of(c).phase_invert,
            ),
            (
                IpcRequest::DevicesDelay {
                    id: mic(),
                    ms: 12.0,
                },
                |c| mic_of(c).delay_ms == 12.0,
            ),
            (
                IpcRequest::DevicesBypass {
                    id: mic(),
                    bypass: true,
                },
                |c| mic_of(c).bypass,
            ),
            (
                IpcRequest::GroupGain {
                    id: "voice".to_string(),
                    db: -4.0,
                },
                |c| c.groups[0].gain_db == -4.0,
            ),
            (
                IpcRequest::GroupEnabled {
                    id: "voice".to_string(),
                    enabled: false,
                },
                |c| !c.groups[0].enabled,
            ),
            (
                IpcRequest::GroupSolo {
                    id: "voice".to_string(),
                    solo: true,
                },
                |c| c.groups[0].solo,
            ),
            (
                IpcRequest::BusGain {
                    id: main(),
                    db: -4.0,
                },
                |c| c.outputs[0].gain_db == -4.0,
            ),
            (
                IpcRequest::BusMute {
                    id: main(),
                    muted: true,
                },
                |c| c.outputs[0].mute,
            ),
            (
                IpcRequest::BusMonitor {
                    id: main(),
                    enabled: true,
                },
                |c| c.outputs[0].monitor,
            ),
            (
                IpcRequest::DevicesEnabled {
                    id: main(),
                    kind: None,
                    enabled: false,
                },
                |c| !c.outputs[0].enabled,
            ),
            (
                IpcRequest::SendSet {
                    input_id: mic(),
                    output_id: main(),
                    level_db: -4.0,
                    tap: Some(SendTap::PreFader),
                },
                |c| {
                    c.sends.iter().any(|s| {
                        s.input_id == "mic" && s.level_db == -4.0 && s.tap == SendTap::PreFader
                    })
                },
            ),
            (
                IpcRequest::MonitorSet {
                    device: Some("Headphones".to_string()),
                },
                |c| c.monitor_device.as_deref() == Some("Headphones"),
            ),
        ];
        for (index, (req, holds)) in cases.into_iter().enumerate() {
            let mut cfg = two_inputs();
            cfg.groups.push(crate::config::ChannelGroup::new(
                "voice",
                "Voice",
                crate::config::GroupKind::Dca,
            ));
            let mut host = Host::with_config(&format!("value-{index}"), cfg);
            assert!(!holds(host.runtime.config()), "{req:?}");
            host.accept(req.clone());
            assert!(holds(host.runtime.config()), "{req:?}");
            host.turn_after(0);
            host.turn_after(50);
            assert!(holds(host.runtime.config()), "{req:?}");
        }
    }

    /// The CLI has saved the value, and nothing waits or is unsaved.
    #[test]
    fn adr0301_i3_requests_leave_what_a_reload_leaves() {
        use crate::edit;

        type Edit = fn(&VoxidConfig) -> VoxidConfig;
        let enabled = |id: &str, kind: Option<&str>, enabled| IpcRequest::DevicesEnabled {
            id: id.to_string(),
            kind: kind.map(str::to_string),
            enabled,
        };
        let send = |id: &str, level_db, tap| IpcRequest::SendSet {
            input_id: id.to_string(),
            output_id: "main".to_string(),
            level_db,
            tap,
        };
        let cases: Vec<(Edit, IpcRequest)> = vec![
            (
                |c| edit::set_enabled(c, None, "mic", false).unwrap(),
                enabled("mic", None, false),
            ),
            (
                |c| edit::set_enabled(c, None, "line", true).unwrap(),
                enabled("line", Some("input"), true),
            ),
            (
                |c| edit::set_enabled(c, None, "main", false).unwrap(),
                enabled("main", None, false),
            ),
            (
                |c| edit::set_enabled(c, None, "main", true).unwrap(),
                enabled("main", Some("output"), true),
            ),
            (
                |c| edit::set_send(c, "mic", "main", -6.0, None).unwrap(),
                send("mic", -6.0, None),
            ),
            (
                |c| edit::set_send(c, "mic", "main", -6.0, Some(SendTap::PreFader)).unwrap(),
                send("mic", -6.0, Some(SendTap::PreFader)),
            ),
            (
                |c| edit::set_send(c, "line", "main", -6.0, None).unwrap(),
                send("line", -6.0, None),
            ),
        ];
        for (index, (edit, request)) in cases.into_iter().enumerate() {
            for has_graph in [false, true] {
                let mut cfg = two_inputs();
                input_mut(&mut cfg, "line").enabled = false;
                cfg.sends.retain(|send| send.input_id == "mic");
                if has_graph {
                    cfg.graph = Some(crate::config::AudioGraphConfig::from_legacy_sends(&cfg));
                }
                let after = |request: IpcRequest, way: &str| {
                    let label = format!("same-as-reload-{index}-{has_graph}-{way}");
                    let mut host = Host::with_config(&label, cfg.clone());
                    host.external_edit(|cfg| *cfg = edit(cfg));
                    host.accept(request);
                    let at_once = host.runtime.config().clone();
                    host.turn_after(0);
                    host.turn_after(50);
                    assert_eq!(host.runtime.config(), &at_once);
                    assert_eq!(at_once, host.file());
                    // Nothing is an unsaved edit: the next file has its own values.
                    host.external_edit(|file| *file = cfg.clone());
                    host.turn_after(0);
                    host.turn_after(50);
                    assert_eq!(host.runtime.config(), &cfg.normalized());
                    at_once
                };
                assert_eq!(
                    after(request.clone(), "value"),
                    after(IpcRequest::ReloadConfig, "reload"),
                    "{request:?}"
                );
            }
        }
    }

    #[test]
    fn adr0301_refusals_of_the_requests_change_nothing() {
        let mut host = Host::with_two_inputs("refused-values");
        let before = host.runtime.config().clone();
        let enabled = |id: &str, kind: &str| IpcRequest::DevicesEnabled {
            id: id.to_string(),
            kind: Some(kind.to_string()),
            enabled: false,
        };
        let send = |input_id: &str, output_id: &str, level_db| IpcRequest::SendSet {
            input_id: input_id.to_string(),
            output_id: output_id.to_string(),
            level_db,
            tap: None,
        };
        for (request, expected) in [
            (enabled("none", "input"), "device_not_found"),
            (enabled("mic", "output"), "device_not_found"),
            (send("mic", "main", f32::NAN), "invalid_gain"),
            (send("none", "main", -6.0), "send_target_not_found"),
            (send("mic", "none", -6.0), "send_target_not_found"),
        ] {
            let answer = host.request(request);
            assert!(
                matches!(&answer, IpcResponse::Error { code, .. } if code == expected),
                "{answer:?}"
            );
        }
        assert_eq!(host.runtime.config(), &before);
    }

    #[test]
    fn adr0241_i6_request_for_an_unknown_device_changes_nothing() {
        let mut host = Host::with_two_inputs("unknown");
        let before = host.runtime.config().clone();
        for (req, expected) in [
            (
                IpcRequest::DevicesPan {
                    id: "none".to_string(),
                    pan: 0.5,
                },
                "input_not_found",
            ),
            (
                IpcRequest::BusGain {
                    id: "none".to_string(),
                    db: -1.0,
                },
                "bus_not_found",
            ),
            (
                IpcRequest::DevicesGain {
                    id: "mic".to_string(),
                    db: f32::NAN,
                },
                "invalid_gain",
            ),
        ] {
            assert!(
                matches!(host.request(req), IpcResponse::Error { code, .. } if code == expected)
            );
        }
        assert_eq!(host.runtime.config(), &before);
    }

    #[test]
    fn adr0241_i6_dropped_keys_are_logged() {
        let mut cfg = two_inputs();
        cfg.outputs.push(OutputDevice::new("aux", "Aux"));
        let mut host = Host::with_config("dropped", cfg);
        let mut edited = host.runtime.config().clone();
        input_mut(&mut edited, "mic").gain_db = -12.0;
        let to_aux = MixerSend {
            output_id: "aux".to_string(),
            ..edited.sends[0].clone()
        };
        edited.sends.push(to_aux);
        host.accept(IpcRequest::CommitConfig {
            config: Box::new(edited),
        });
        host.external_edit(|cfg| cfg.outputs.retain(|output| output.id != "aux"));
        host.turn_after(0);
        host.turn_after(50);
        host.assert_gain(-12.0);
        assert_eq!(host.runtime.config().sends, host.file().sends);
        let logs: String = fs::read_dir(host.dir.join("logs"))
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert!(logs.contains("unsaved edits that no longer fit were dropped: sends"));
    }

    #[test]
    fn adr0241_i6_disconnect_fallback_returns_to_the_file_and_the_live_gain_stays() {
        let mut cfg = two_inputs();
        cfg.obs_websocket.on_disconnect = crate::config::ObsDisconnectPolicy::FallbackSnapshot;
        cfg.obs_websocket.fallback_snapshot = Some("safe".to_string());
        let mut host = Host::with_config("fallback", cfg);
        host.live_gain(-12.0);
        let mut safe = host.runtime.config().clone();
        input_mut(&mut safe, "line").gain_db = -20.0;
        let safe = crate::edit::capture_snapshot(&safe, "safe", "Safe").unwrap();
        crate::fs::save_snapshot(&host.path, &safe).unwrap();

        host.obs_event(ObsInboundEvent::Disconnected {
            reason: "closed".to_string(),
        });
        assert_eq!(host.input("line").gain_db, -20.0);

        host.external_edit(|cfg| input_mut(cfg, "line").mute = true);
        host.turns_keep_gain(-12.0);
        assert_eq!(host.input("line").gain_db, 0.0);
    }

    #[test]
    fn adr0287_i5_scene_with_a_snapshot_stays_until_a_save() {
        let mut cfg = two_inputs();
        cfg.obs_websocket.scene_bindings.push(ObsSceneBinding {
            scene_name: "Live".to_string(),
            config_profile_id: None,
            snapshot_id: Some("live".to_string()),
            profile_id: None,
        });
        let mut host = Host::with_config("scene-snapshot", cfg);
        let mut live = host.runtime.config().clone();
        input_mut(&mut live, "line").enabled = false;
        let live = crate::edit::capture_snapshot(&live, "live", "Live").unwrap();
        crate::fs::save_snapshot(&host.path, &live).unwrap();
        host.obs_event(ObsInboundEvent::ProgramSceneChanged {
            scene_name: "Live".to_string(),
        });
        host.heard_db("mic");
        host.turn_after(10);
        host.turn_after(100);
        assert!(!host.input("line").enabled);

        host.external_edit(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
        host.turn_after(10);
        host.turn_after(100);
        assert!(host.input("line").enabled);
    }

    fn fill_queue(host: &mut Host) {
        while host
            .runtime
            .send_command(EngineCommand::SetMasterBypass(false))
            .is_ok()
        {}
    }

    fn code(answer: &IpcResponse) -> &str {
        match answer {
            IpcResponse::Error { code, .. } => code,
            _ => "",
        }
    }

    #[test]
    fn adr0287_i9_adr0300_i1_refusals_have_their_own_codes() {
        let mut host = Host::new("codes");
        fill_queue(&mut host);
        let mut louder = host.with_gain(-6.0);
        let answer = host.request(IpcRequest::CommitConfig {
            config: Box::new(louder.clone()),
        });
        assert_eq!(code(&answer), "command_queue_full");
        assert_eq!(host.runtime.config_revision(), 0);

        louder.inputs[0].mute = true;
        let answer = host.request(IpcRequest::CommitConfig {
            config: Box::new(louder),
        });
        assert_eq!(code(&answer), "only_stops_applied");
        assert_eq!(host.runtime.config_revision(), 1);
        assert!(host.input("mic").mute);
        assert_eq!(host.gain(), 0.0);

        // The mute is an edit of the client, so another change of the file does not undo it.
        host.heard_db("mic");
        host.external_edit(|cfg| cfg.inputs[0].gain_db = -3.0);
        host.turn_after(10);
        host.turn_after(1000);
        assert_eq!(host.gain(), -3.0);
        assert!(host.input("mic").mute);
    }

    #[test]
    fn adr0287_i9_adr0300_i1_reload_for_a_client_is_split_and_the_watched_file_is_not() {
        let mut host = Host::new("reload");
        let mut next = host.with_gain(-6.0);
        next.inputs[0].mute = true;
        fill_queue(&mut host);
        host.save(&next);
        host.turn_after(10);
        host.turn_after(1000);
        assert_eq!(host.runtime.config_revision(), 0);
        assert!(!host.input("mic").mute);

        let answer = host.request(IpcRequest::ReloadConfig);
        assert_eq!(code(&answer), "only_stops_applied");
        assert!(host.input("mic").mute);
        assert_eq!(host.gain(), 0.0);
    }

    /// The audio thread can empty the queue at any moment of a reload that was just refused.
    #[test]
    fn adr0287_i9_reload_that_fits_after_all_is_reported_as_done() {
        let mut host = Host::new("reload-late");
        let mut graph = host.runtime.take_graph().unwrap();
        let drain = |graph: &mut crate::engine::AudioGraph| {
            let (mut output, mut monitor) = ([[0.0_f32; 2]; 1], [[0.0_f32; 2]; 1]);
            graph.process_block(&[&[[0.0; 2]; 1]], &mut [&mut output], &mut monitor, 1);
        };
        let save = |host: &mut Host, round: u32| {
            let mut cfg = host.file();
            cfg.inputs[0].gain_db = -(round as f32) / 100.0;
            host.save(&cfg);
            cfg
        };
        fill_queue(&mut host);
        save(&mut host, 0);
        let started = Instant::now();
        let answer = host.request(IpcRequest::ReloadConfig);
        let whole = started.elapsed();
        assert_eq!(code(&answer), "");

        const ROUNDS: u32 = 400;
        let mut done = 0;
        for round in 1..=ROUNDS {
            fill_queue(&mut host);
            let file = save(&mut host, round);
            let start = std::sync::Barrier::new(2);
            let answer = std::thread::scope(|scope| {
                scope.spawn(|| {
                    start.wait();
                    let from = Instant::now();
                    while from.elapsed() < whole * 2 * round / ROUNDS {
                        std::hint::spin_loop();
                    }
                    drain(&mut graph);
                });
                start.wait();
                host.request(IpcRequest::ReloadConfig)
            });
            match code(&answer) {
                "" => {
                    done += 1;
                    assert_eq!(host.gain(), file.inputs[0].gain_db);
                    assert_eq!(host.edits.file().inputs[0].gain_db, file.inputs[0].gain_db);
                }
                other => assert_eq!(other, "command_queue_full", "{answer:?}"),
            }
        }
        assert!(done > 0);
    }
}
