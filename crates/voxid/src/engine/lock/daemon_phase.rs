//! `engine.state`: how far the daemon that holds `engine.lock` has started (root ADR 0260).
//!
//! The daemon does not answer over IPC before its main loop runs, so it writes its phase into a
//! file. The file can be left over from a killed daemon, so a reader trusts it only while the
//! process that wrote it lives and holds the lock.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use super::{is_runtime_lock_held, lock_file_path};

const STATE_FILENAME: &str = "engine.state";

/// Longest time for which a daemon in the phase `starting` counts as starting.
pub const STARTUP_GRACE: Duration = Duration::from_secs(120);

/// How long a reader waits before it looks once more at a holder without a state of its own.
const UNKNOWN_RETRY_DELAY: Duration = Duration::from_secs(1);

/// Contents of `engine.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineState {
    pub pid: u32,
    /// Start time of the process in the unit of the OS. Only comparable for equality.
    pub process_started: u64,
    pub phase: EnginePhase,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnginePhase {
    Starting,
    Ready,
}

/// What a reader concludes about the daemon of a runtime directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonPhase {
    NotRunning,
    /// The lock is held, but `engine.state` does not tell by whom or how far it is.
    Unknown,
    Ready,
    Starting,
    /// Has been starting for [`STARTUP_GRACE`] or longer.
    StartupOverdue,
}

/// Returns `<runtime_dir>/engine.state`.
#[must_use]
pub fn engine_state_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(STATE_FILENAME)
}

/// What a reader sees of a runtime directory at one time.
#[derive(Debug, Clone, Copy)]
struct Observation {
    is_lock_held: bool,
    /// `None` where the lock file cannot be read while it is held (Windows).
    lock_pid: Option<u32>,
    /// `engine.state` and when it was written.
    state: Option<(EngineState, SystemTime)>,
    /// When the process with the PID in `engine.state` started. `None` if there is none.
    process_started: Option<u64>,
}

impl Observation {
    fn read(runtime_dir: &Path) -> Self {
        let state = read_engine_state(&engine_state_path(runtime_dir));
        Self {
            is_lock_held: is_runtime_lock_held(runtime_dir),
            lock_pid: fs::read_to_string(lock_file_path(runtime_dir))
                .ok()
                .and_then(|text| text.trim().parse().ok()),
            process_started: state.and_then(|(state, _)| process_started(state.pid).ok()),
            state,
        }
    }

    fn phase(&self, now: SystemTime) -> DaemonPhase {
        if !self.is_lock_held {
            return DaemonPhase::NotRunning;
        }
        let Some((state, written_at)) = self.state.filter(|(state, _)| self.is_of_holder(state))
        else {
            return DaemonPhase::Unknown;
        };
        // A time in the future means that the clock was set back.
        let is_recent = now
            .duration_since(written_at)
            .is_ok_and(|age| age < STARTUP_GRACE);
        match state.phase {
            EnginePhase::Ready => DaemonPhase::Ready,
            EnginePhase::Starting if is_recent => DaemonPhase::Starting,
            EnginePhase::Starting => DaemonPhase::StartupOverdue,
        }
    }

    fn is_of_holder(&self, state: &EngineState) -> bool {
        self.process_started == Some(state.process_started)
            && self.lock_pid.is_none_or(|pid| pid == state.pid)
    }
}

fn read_engine_state(path: &Path) -> Option<(EngineState, SystemTime)> {
    let written_at = fs::metadata(path).ok()?.modified().ok()?;
    let state = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    Some((state, written_at))
}

/// Looks at the daemon of `runtime_dir` once, without waiting.
#[must_use]
pub fn daemon_phase(runtime_dir: &Path) -> DaemonPhase {
    Observation::read(runtime_dir).phase(SystemTime::now())
}

/// Like [`daemon_phase`], but looks once more after a second at a holder that has not written its
/// state yet.
#[must_use]
pub fn settled_daemon_phase(runtime_dir: &Path) -> DaemonPhase {
    match daemon_phase(runtime_dir) {
        DaemonPhase::Unknown => {
            std::thread::sleep(UNKNOWN_RETRY_DELAY);
            daemon_phase(runtime_dir)
        }
        phase => phase,
    }
}

/// PID of the daemon of `runtime_dir` while it is starting.
///
/// To look at the lock takes it for a moment, which would make a daemon fail that starts just
/// then. So this looks at it only when the process in `engine.state` still lives.
#[must_use]
pub fn starting_daemon_pid(runtime_dir: &Path) -> Option<u32> {
    let (state, _) = read_engine_state(&engine_state_path(runtime_dir))?;
    if process_started(state.pid).ok()? != state.process_started {
        return None;
    }
    (daemon_phase(runtime_dir) == DaemonPhase::Starting).then_some(state.pid)
}

/// `engine.state` of this process, which holds the lock. Dropping it deletes the file, so drop it
/// before the lock.
#[derive(Debug)]
pub struct EngineStateFile {
    path: PathBuf,
}

impl EngineStateFile {
    /// Writes the phase `starting`. Without the file, the daemon only looks like an old one, so a
    /// failure is reported and does not stop it.
    #[must_use]
    pub fn starting(runtime_dir: &Path) -> Self {
        let file = Self {
            path: engine_state_path(runtime_dir),
        };
        file.write(EnginePhase::Starting);
        file
    }

    /// Writes the phase `ready`, just before the main loop.
    pub fn mark_ready(&self) {
        self.write(EnginePhase::Ready);
    }

    fn write(&self, phase: EnginePhase) {
        if let Err(err) = self.try_write(phase) {
            eprintln!(
                "voxid: warning: cannot write {}: {err}",
                self.path.display()
            );
        }
    }

    fn try_write(&self, phase: EnginePhase) -> io::Result<()> {
        let pid = std::process::id();
        let state = EngineState {
            pid,
            process_started: process_started(pid)?,
            phase,
        };
        // Readers never see half of it.
        let next = self.path.with_extension("state.next");
        fs::write(&next, serde_json::to_vec(&state)?)?;
        fs::rename(&next, &self.path)
    }
}

impl Drop for EngineStateFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Start time of the process `pid`, in the unit of the OS.
#[cfg(target_os = "macos")]
fn process_started(pid: u32) -> io::Result<u64> {
    let pid = libc::c_int::try_from(pid).map_err(io::Error::other)?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is writable for `size` bytes, and all-zero bytes are a valid `proc_bsdinfo`.
    let (written, info) = unsafe {
        let written = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        );
        (written, info.assume_init())
    };
    if written != size {
        return Err(io::Error::last_os_error());
    }
    Ok(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

/// Start time of the process `pid`, in the unit of the OS.
#[cfg(target_os = "linux")]
fn process_started(pid: u32) -> io::Result<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    // The name in field 2 may contain spaces and parentheses. `starttime` is field 22.
    stat.rsplit_once(')')
        .and_then(|(_, fields)| fields.split_whitespace().nth(22 - 3))
        .and_then(|field| field.parse().ok())
        .ok_or_else(|| io::Error::other("unexpected format of /proc/<pid>/stat"))
}

/// Start time of the process `pid`, in the unit of the OS.
#[cfg(windows)]
fn process_started(pid: u32) -> io::Result<u64> {
    crate::win32::process_creation_time(pid)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn process_started(_pid: u32) -> io::Result<u64> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(test)]
mod tests {
    use super::super::RuntimeLock;
    use super::*;

    const STARTED: u64 = 7;

    /// A holder that wrote its state `age` ago.
    fn observed(phase: EnginePhase, now: SystemTime, age: Duration) -> Observation {
        let state = EngineState {
            pid: 10,
            process_started: STARTED,
            phase,
        };
        Observation {
            is_lock_held: true,
            lock_pid: Some(10),
            state: Some((state, now - age)),
            process_started: Some(STARTED),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("voxid-0260-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn adr0260_i3_starting_ends_after_the_grace() {
        let now = SystemTime::now();
        let at = |phase, age| observed(phase, now, age).phase(now);
        let just_before = STARTUP_GRACE - Duration::from_millis(1);
        for (phase, age, expected) in [
            (EnginePhase::Starting, Duration::ZERO, DaemonPhase::Starting),
            (EnginePhase::Starting, just_before, DaemonPhase::Starting),
            (
                EnginePhase::Starting,
                STARTUP_GRACE,
                DaemonPhase::StartupOverdue,
            ),
            (EnginePhase::Ready, Duration::ZERO, DaemonPhase::Ready),
            (EnginePhase::Ready, STARTUP_GRACE * 2, DaemonPhase::Ready),
        ] {
            assert_eq!(at(phase, age), expected, "{phase:?} {age:?}");
        }
        let mut from_the_future = observed(EnginePhase::Starting, now, Duration::ZERO);
        from_the_future.state.as_mut().unwrap().1 = now + Duration::from_secs(1);
        assert_eq!(from_the_future.phase(now), DaemonPhase::StartupOverdue);
    }

    #[test]
    fn adr0260_i2_state_of_another_process_is_not_believed() {
        let now = SystemTime::now();
        for phase in [EnginePhase::Starting, EnginePhase::Ready] {
            let holder = observed(phase, now, Duration::ZERO);
            for (what, changed, expected) in [
                (
                    "no lock",
                    Observation {
                        is_lock_held: false,
                        ..holder
                    },
                    DaemonPhase::NotRunning,
                ),
                (
                    "no state",
                    Observation {
                        state: None,
                        ..holder
                    },
                    DaemonPhase::Unknown,
                ),
                (
                    "no process",
                    Observation {
                        process_started: None,
                        ..holder
                    },
                    DaemonPhase::Unknown,
                ),
                (
                    "a reused PID",
                    Observation {
                        process_started: Some(STARTED + 1),
                        ..holder
                    },
                    DaemonPhase::Unknown,
                ),
                (
                    "another holder",
                    Observation {
                        lock_pid: Some(11),
                        ..holder
                    },
                    DaemonPhase::Unknown,
                ),
            ] {
                assert_eq!(changed.phase(now), expected, "{what}, {phase:?}");
            }
            // Windows does not let others read the locked file.
            let unreadable = Observation {
                lock_pid: None,
                ..holder
            };
            assert_eq!(unreadable.phase(now), holder.phase(now));
        }
    }

    #[test]
    fn adr0260_i3_unreadable_state_is_unknown() {
        let dir = temp_dir("unreadable");
        let _lock = RuntimeLock::acquire(&dir).unwrap();
        assert_eq!(daemon_phase(&dir), DaemonPhase::Unknown);
        for text in ["", r#"{"pid":1,"process_st"#] {
            fs::write(engine_state_path(&dir), text).unwrap();
            assert_eq!(daemon_phase(&dir), DaemonPhase::Unknown, "{text:?}");
            assert_eq!(starting_daemon_pid(&dir), None);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adr0260_i2_daemon_writes_and_removes_its_state() {
        let dir = temp_dir("written");
        let lock = RuntimeLock::acquire(&dir).unwrap();
        let state = EngineStateFile::starting(&dir);
        assert_eq!(daemon_phase(&dir), DaemonPhase::Starting);
        assert_eq!(starting_daemon_pid(&dir), Some(std::process::id()));
        state.mark_ready();
        assert_eq!(daemon_phase(&dir), DaemonPhase::Ready);
        assert_eq!(starting_daemon_pid(&dir), None);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);

        // Left over from a killed daemon.
        let left = fs::read(engine_state_path(&dir)).unwrap();
        drop(state);
        assert!(!engine_state_path(&dir).exists());
        fs::write(engine_state_path(&dir), left).unwrap();
        drop(lock);
        assert_eq!(daemon_phase(&dir), DaemonPhase::NotRunning);
        let _ = fs::remove_dir_all(&dir);
    }
}
