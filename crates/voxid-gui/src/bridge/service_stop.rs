//! Stops the OS service of the resident daemon for `Stop Engine & Quit` (root ADR 0242).
//!
//! `IpcRequest::Shutdown` alone ends the running daemon, but the service then starts another
//! one. `voxid daemon stop` keeps the service stopped until the next login.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::ipc::voxid_cli_candidates;
use super::startup::detach_daemon_command;

/// How long quitting waits for `voxid daemon stop`.
pub const SERVICE_STOP_TIMEOUT: Duration = Duration::from_secs(3);

/// Stops the resident daemon together with its OS service.
pub trait ServiceStopper: Send + 'static {
    /// Whether the service runs the daemon of `runtime_dir`. Development and test instances
    /// live elsewhere and must leave the user's service alone.
    fn owns(&self, runtime_dir: &Path) -> bool;

    /// Stops the service and the daemon. `Ok` also covers a stop that is still in progress
    /// after [`SERVICE_STOP_TIMEOUT`].
    fn stop(&self, config_path: &Path, runtime_dir: &Path) -> Result<(), String>;
}

/// [`ServiceStopper`] that runs `voxid --config <path> daemon stop`.
#[derive(Debug, Default)]
pub struct CliServiceStopper;

impl ServiceStopper for CliServiceStopper {
    fn owns(&self, runtime_dir: &Path) -> bool {
        voxid::engine::service_runtime_dir().is_some_and(|dir| dir == runtime_dir)
    }

    fn stop(&self, config_path: &Path, runtime_dir: &Path) -> Result<(), String> {
        let mut last_err = String::from("voxid binary not found");
        for bin in voxid_cli_candidates() {
            let mut cmd = Command::new(&bin);
            cmd.env("VOXID_RUNTIME_DIR", runtime_dir)
                .arg("--config")
                .arg(config_path)
                .args(["daemon", "stop"]);
            match run_detached(cmd, SERVICE_STOP_TIMEOUT) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    last_err = format!("{}: {err}", bin.display());
                }
                Err(err) => return Err(format!("failed to execute {}: {err}", bin.display())),
                Ok(Some(status)) if !status.success() => {
                    return Err(format!("`voxid daemon stop` failed: {status}"));
                }
                Ok(_) => return Ok(()),
            }
        }
        Err(last_err)
    }
}

/// Runs `cmd` in a session of its own, so it survives the exit of the GUI. Returns `None` when
/// it still runs after `timeout`.
fn run_detached(
    mut cmd: Command,
    timeout: Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    detach_daemon_command(&mut cmd);
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0242_i5_cli_stopper_leaves_other_runtime_dirs_alone() {
        let stopper = CliServiceStopper;
        assert!(!stopper.owns(Path::new("")));
        assert!(!stopper.owns(&std::env::temp_dir().join("vx242-dev").join("rt")));
        if let Some(dir) = voxid::engine::service_runtime_dir() {
            assert!(stopper.owns(&dir));
            assert!(!stopper.owns(&dir.join("nested")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn adr0242_i5_slow_stop_does_not_block_quitting() {
        let mut slow = Command::new("sleep");
        slow.arg("5");
        assert!(
            run_detached(slow, Duration::from_millis(50))
                .unwrap()
                .is_none()
        );
        assert!(
            !run_detached(Command::new("false"), Duration::from_secs(60))
                .unwrap()
                .unwrap()
                .success()
        );
        assert!(run_detached(Command::new("vx242-no-such"), Duration::ZERO).is_err());
    }
}
