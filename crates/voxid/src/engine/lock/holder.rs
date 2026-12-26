//! The daemon that holds `engine.lock`, told apart from the one that comes after it, and its end
//! without its cooperation (root ADR 0255).

use std::path::Path;
use std::time::SystemTime;

use super::daemon_phase::{DaemonPhase, Observation};
use super::process::{Process, is_running};
use crate::daemon::{ForceStopFacts, ForceStopRefusal, ProcessIdentity, check_force_stop};

/// The process that held `engine.lock` when it was looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockHolder {
    /// `None` when neither `engine.state` nor `engine.lock` tells it.
    pub pid: Option<u32>,
    /// `None` when `engine.state` does not describe the holder.
    pub identity: Option<ProcessIdentity>,
}

impl LockHolder {
    /// Looks at the lock of `runtime_dir`, which takes it for a moment if nobody holds it.
    #[must_use]
    pub fn find(runtime_dir: &Path) -> Option<Self> {
        let seen = Observation::read(runtime_dir);
        if !seen.is_lock_held {
            return None;
        }
        let identity = seen.state_of_holder().map(|state| ProcessIdentity {
            pid: state.pid,
            started: state.process_started,
        });
        Some(Self {
            pid: identity.map(|identity| identity.pid).or(seen.lock_pid),
            identity,
        })
    }

    /// Whether this process still holds the lock. When nothing tells the two apart, they count as
    /// the same one, but a holder that is known now is not one that was unknown.
    #[must_use]
    pub fn still_holds(&self, runtime_dir: &Path) -> bool {
        Self::find(runtime_dir).is_some_and(|now| {
            let is_same_pid = now.pid.is_none_or(|pid| self.pid == Some(pid));
            let is_same_process = now
                .identity
                .is_none_or(|now| self.identity.is_none_or(|old| old == now));
            is_same_pid && is_same_process
        })
    }

    /// Whether this process neither runs nor holds the lock any more.
    #[must_use]
    pub fn has_ended(&self, runtime_dir: &Path) -> bool {
        let runs = self
            .pid
            .is_some_and(|pid| is_running(pid, self.identity.map(|identity| identity.started)));
        !runs && !self.still_holds(runtime_dir)
    }
}

/// Ends `holder` with `SIGKILL` or `TerminateProcess` if it is certain that it is the daemon of
/// this user that holds the lock of `runtime_dir`. Does not wait for its end.
pub fn end_daemon(runtime_dir: &Path, holder: &LockHolder) -> Result<(), ForceStopRefusal> {
    let remembered = holder.identity.ok_or(ForceStopRefusal::UnknownHolder)?;
    let failed = |err: std::io::Error| ForceStopRefusal::Failed(err.to_string());
    let process = Process::open(remembered.pid).map_err(failed)?;
    let seen = Observation::read(runtime_dir);
    check_force_stop(&ForceStopFacts {
        remembered,
        is_lock_held: seen.is_lock_held,
        recorded: seen.state.map(|(state, _)| ProcessIdentity {
            pid: state.pid,
            started: state.process_started,
        }),
        is_starting: seen.phase(SystemTime::now()) == DaemonPhase::Starting,
        lock_pid: seen.lock_pid,
        is_lock_pid_readable: cfg!(not(windows)),
        process: process.facts().map_err(failed)?,
    })?;
    process.end().map_err(failed)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::super::{EngineStateFile, RuntimeLock, engine_state_path, lock_file_path};
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("voxid-0255-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn adr0255_i2_another_holder_is_not_the_remembered_one() {
        let dir = temp_dir("holder");
        assert_eq!(LockHolder::find(&dir), None);
        let lock = RuntimeLock::acquire(&dir).unwrap();
        let without_state = LockHolder::find(&dir).unwrap();
        assert_eq!(without_state.identity, None);
        let state = EngineStateFile::starting(&dir);
        state.mark_ready();
        let holder = LockHolder::find(&dir).unwrap();
        let identity = holder.identity.unwrap();
        assert_eq!(identity.pid, std::process::id());
        assert!(holder.still_holds(&dir) && !holder.has_ended(&dir));
        // Windows cannot read the PID in the lock file.
        assert_eq!(without_state.still_holds(&dir), cfg!(not(windows)));

        let later = LockHolder {
            identity: Some(ProcessIdentity {
                started: identity.started + 1,
                ..identity
            }),
            ..holder
        };
        assert!(!later.still_holds(&dir) && later.has_ended(&dir));

        // Nothing was known of the first holder, so that it is this one cannot be told.
        let unknown = LockHolder {
            pid: None,
            identity: None,
        };
        assert!(!unknown.still_holds(&dir));

        drop(state);
        drop(lock);
        assert!(!holder.still_holds(&dir));
        assert!(!holder.has_ended(&dir), "the process still runs");
        let _ = fs::remove_dir_all(&dir);
    }

    /// This process holds the lock, but its name is not `voxid`.
    #[test]
    fn adr0255_i3_holder_with_another_name_is_not_ended() {
        let dir = temp_dir("name");
        let _lock = RuntimeLock::acquire(&dir).unwrap();
        let state = EngineStateFile::starting(&dir);
        let holder = LockHolder::find(&dir).unwrap();
        assert_eq!(
            end_daemon(&dir, &holder),
            Err(ForceStopRefusal::Starting),
            "a starting daemon is never ended"
        );
        state.mark_ready();
        assert_eq!(
            end_daemon(&dir, &holder),
            Err(ForceStopRefusal::NotTheDaemon)
        );
        fs::remove_file(engine_state_path(&dir)).unwrap();
        let unknown = LockHolder::find(&dir).unwrap();
        assert!(lock_file_path(&dir).exists());
        assert_eq!(
            end_daemon(&dir, &unknown),
            Err(ForceStopRefusal::UnknownHolder)
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
