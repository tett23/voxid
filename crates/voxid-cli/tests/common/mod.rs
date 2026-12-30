//! Shared helper that keeps `voxid` child processes away from the developer's resident
//! daemon, runtime directory, configuration, and logs (root ADR 0224).

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A `voxid` command whose environment points only below `root` (root ADR 0224 I3).
///
/// `VOXID_TEST_SHM_FILE` keeps `voxid run` from initializing `/voxid-shm-v1`, which a running
/// Voxid shares with its HAL driver.
/// `VOXID_SERVICE_COMMAND_LOG` keeps `launchctl`, `systemctl`, `schtasks`, and `reg` from
/// being spawned. `XDG_RUNTIME_DIR` is left alone because PipeWire clients need it and
/// `VOXID_RUNTIME_DIR` takes precedence for `voxid`.
pub fn isolated_voxid(root: &Path) -> Command {
    let home = root.join("home");
    let tmp = root.join("tmp");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&tmp).unwrap();

    let mut command = Command::new(env!("CARGO_BIN_EXE_voxid"));
    command
        .env_remove("VOXID_CONFIG")
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_STATE_HOME", home.join(".local").join("state"))
        .env("APPDATA", home.join("AppData").join("Roaming"))
        .env("LOCALAPPDATA", home.join("AppData").join("Local"))
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("TMPDIR", &tmp)
        .env("VOXID_RUNTIME_DIR", root.join("rt"))
        .env("VOXID_LOG_DIR", root.join("logs"))
        .env("VOXID_TEST_SHM_FILE", root.join("audio.shm"))
        .env("VOXID_SERVICE_COMMAND_LOG", service_command_log(root));
    command
}

/// Ends the player that commands below `root` have started, which is not a child of the test, also
/// when the test fails (root ADR 0262).
pub struct EndsPlayer(pub PathBuf);

impl Drop for EndsPlayer {
    fn drop(&mut self) {
        let stopped = isolated_voxid(&self.0)
            .arg("--config")
            .arg(self.0.join("config.toml"))
            .args(["player", "stop"])
            .output();
        if !std::thread::panicking() {
            let stopped = stopped.unwrap();
            assert!(stopped.status.success(), "{stopped:?}");
            #[cfg(any(unix, windows))]
            assert!(!voxid::player::service::is_running(&self.0.join("rt")));
        }
    }
}

/// Where a `voxid` started by [`isolated_voxid`] records service manager commands.
pub fn service_command_log(root: &Path) -> PathBuf {
    root.join("service-commands.log")
}

/// Root for commands of tests that have no temporary directory of their own.
///
/// It lives in the `target` directory, so its path can be too long for a Unix socket. Tests
/// that start a daemon must use a short temporary directory instead.
pub fn shared_root() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(env!("CARGO_CRATE_NAME"))
}
