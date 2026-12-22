//! Watch state of `config.toml` and the active snapshot file
//! (docs/adr/0005-audio-engine-runtime-and-control-plane.md section 4).
//!
//! A front end sends an edit over IPC and saves `config.toml` itself, often seconds later
//! (ADR 0072), so the file can be older than the running configuration. The daemon
//! therefore looks at the file before every request: a save that says what the engine
//! already runs settles there, and cannot undo the edit that the request carries.
//!
//! Two cases still reload an older file over a newer edit: an edit that arrives within
//! [`RELOAD_DEBOUNCE`] after another program changed the file, and a save that contains a
//! change the engine got only as `SendCommand`, which `runtime.config()` does not record.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::config::VoxidConfig;
use crate::engine::{
    AudioEngineRuntime, EngineReconciler, ReconcilePlan, commit_config_on_runtime,
};

use super::DaemonLogger;

/// How long a changed file must rest before it is reloaded (ADR 0005 section 4).
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(50);

/// Modification times of the watched files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileStamps {
    config: Option<SystemTime>,
    snapshot: Option<SystemTime>,
}

impl FileStamps {
    pub(super) fn read(path: &Path, config: &VoxidConfig) -> Self {
        Self {
            config: file_mtime(path),
            snapshot: active_snapshot_path(path, config).and_then(|p| file_mtime(&p)),
        }
    }
}

/// Last seen files and the reload they are waiting for. The caller supplies the time.
#[derive(Debug)]
pub(super) struct ConfigWatch {
    seen: FileStamps,
    reload_at: Option<Instant>,
}

impl ConfigWatch {
    pub(super) const fn new(seen: FileStamps) -> Self {
        Self {
            seen,
            reload_at: None,
        }
    }

    /// Records `stamps`. When they changed, `settle` compares the file with the engine:
    /// `true` means there is nothing left to reload, `false` schedules a reload.
    /// Returns whether the change settled. `settle` does not run for unchanged stamps.
    fn observe(&mut self, stamps: FileStamps, now: Instant, settle: impl FnOnce() -> bool) -> bool {
        if stamps == self.seen {
            return false;
        }
        self.seen = stamps;
        let settled = settle();
        self.reload_at = (!settled).then(|| now + RELOAD_DEBOUNCE);
        settled
    }

    /// Returns `true` once when the scheduled reload is due.
    pub(super) fn take_due(&mut self, now: Instant) -> bool {
        let due = self.reload_at.is_some_and(|deadline| now >= deadline);
        if due {
            self.reload_at = None;
        }
        due
    }

    pub(super) const fn reload_at(&self) -> Option<Instant> {
        self.reload_at
    }
}

/// Checks the watched files, and takes over a file that needs no engine change.
/// Returns whether it did. Call it before each request is applied.
pub(super) fn observe_config_files(
    path: &Path,
    watch: &mut ConfigWatch,
    runtime: &mut AudioEngineRuntime,
    logger: &mut DaemonLogger,
    now: Instant,
) -> bool {
    let stamps = FileStamps::read(path, runtime.config());
    watch.observe(stamps, now, || adopt_equivalent_file(path, runtime, logger))
}

/// Takes over fields that the engine does not act on (UI layout, logging). Leaves the
/// runtime alone and returns `false` when the file is invalid or needs an engine change.
fn adopt_equivalent_file(
    path: &Path,
    runtime: &mut AudioEngineRuntime,
    logger: &mut DaemonLogger,
) -> bool {
    let Some(next) = fs::read_to_string(path)
        .ok()
        .and_then(|text| VoxidConfig::from_toml_str(&text).ok())
    else {
        return false;
    };
    if !matches!(
        EngineReconciler::diff(runtime.config(), &next),
        Ok(ReconcilePlan::NoOp)
    ) || commit_config_on_runtime(runtime, next, None).is_err()
    {
        return false;
    }
    logger.sync_from_config(runtime.config());
    true
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn active_snapshot_path(config_path: &Path, config: &VoxidConfig) -> Option<PathBuf> {
    let id = config.active_snapshot.as_deref()?;
    let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
    Some(parent.join("snapshots").join(format!("{id}.toml")))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::config::{InputDevice, OutputDevice};
    use crate::engine::RuntimeMode;

    /// A daemon without its loop: the test decides what happens and when.
    struct Host {
        dir: PathBuf,
        path: PathBuf,
        watch: ConfigWatch,
        runtime: AudioEngineRuntime,
        logger: DaemonLogger,
        saves: u64,
        now: Instant,
    }

    impl Host {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("vx-watch-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("config.toml");
            let mut cfg = VoxidConfig::default();
            cfg.inputs.push(InputDevice::new("mic", "Mic"));
            cfg.outputs.push(OutputDevice::new("main", "Main"));
            crate::fs::save_config(&path, &cfg).unwrap();
            let runtime =
                AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
                    .unwrap();
            let logger = DaemonLogger::open(&cfg, Some(&dir.join("logs")));
            let watch = ConfigWatch::new(FileStamps::read(&path, runtime.config()));
            Self {
                dir,
                path,
                watch,
                runtime,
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
            if self.watch.take_due(self.now) {
                let _ = super::super::reload_from_disk(
                    &self.path,
                    &mut self.runtime,
                    None,
                    &mut VecDeque::new(),
                    &mut self.logger,
                );
            }
        }

        fn gain(&self) -> f32 {
            self.runtime.config().inputs[0].gain_db
        }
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
        let mut watch = ConfigWatch::new(stamps);
        assert!(!watch.observe(stamps, host.now, || panic!("read an unchanged file")));
        assert_eq!(watch.reload_at(), None);
    }
}
