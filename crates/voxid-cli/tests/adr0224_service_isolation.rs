//! root ADR 0224: tests never reach the developer's resident daemon, service manager, or logs.

#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::daemon::{DaemonServiceKind, ServiceRole, schtasks_create_args, service_path};
use voxid::driver::EXIT_IOERR;
use voxid::engine::{
    IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, engine_endpoint, is_runtime_lock_held,
};

use common::{isolated_voxid, service_command_log, shared_root};

/// Temporary root that shuts down a daemon left behind by a failed test.
struct TestRoot(PathBuf);

impl TestRoot {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let dir =
            std::env::temp_dir().join(format!("vx224-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn runtime_dir(&self) -> PathBuf {
        self.0.join("rt")
    }

    fn write_config(&self) -> PathBuf {
        let path = self.0.join("config.toml");
        voxid::fs::save_config(&path, &voxid::config::VoxidConfig::default()).unwrap();
        path
    }

    /// `isolated_voxid` that also keeps a started daemon off the shared audio memory.
    fn voxid(&self) -> Command {
        let mut command = isolated_voxid(&self.0);
        command
            .env("VOXID_TEST_SHM_FILE", self.0.join("audio.shm"))
            .env(
                "VOXID_TELEMETRY_SHM_NAME",
                format!("file:{}", self.0.join("telemetry.shm").display()),
            );
        command
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = voxid::engine::send_ipc_request(
            engine_endpoint(&self.runtime_dir()),
            &IpcRequest::Shutdown,
        );
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn daemon_answers(runtime_dir: &Path) -> bool {
    matches!(
        voxid::engine::send_ipc_request(
            engine_endpoint(runtime_dir),
            &IpcRequest::Hello {
                protocol_version: IPC_PROTOCOL_VERSION,
            },
        ),
        Ok(IpcResponse::Hello { .. })
    )
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn adr0224_i2_record_mode_fails_closed_when_log_unwritable() {
    let root = TestRoot::new("i2");
    let config = root.write_config();
    let log = root.0.join("missing").join("service-commands.log");

    let out = root
        .voxid()
        .env("VOXID_SERVICE_COMMAND_LOG", &log)
        .arg("--config")
        .arg(&config)
        .args(["daemon", "install", "--no-start"])
        .output()
        .unwrap();
    // On macOS `launchctl` is skipped outside the login user's home, so nothing is recorded.
    if DaemonServiceKind::current() != DaemonServiceKind::MacOsLaunchAgent {
        assert_eq!(
            out.status.code(),
            Some(i32::from(EXIT_IOERR)),
            "stderr: {}",
            stderr(&out)
        );
    }
    assert!(!log.exists());
}

#[test]
fn adr0224_i3_isolated_voxid_redirects_every_environment_root() {
    let root = shared_root();
    let command = isolated_voxid(&root);
    let value = |key: &str| {
        command
            .get_envs()
            .find(|(k, _)| *k == OsStr::new(key))
            .map(|(_, v)| v)
    };

    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
        "TMPDIR",
        "VOXID_RUNTIME_DIR",
        "VOXID_LOG_DIR",
        "VOXID_SERVICE_COMMAND_LOG",
    ] {
        let path = value(key).flatten().map(Path::new);
        assert!(
            path.is_some_and(|p| p.starts_with(&root) && p != root),
            "{key}={path:?} must be below {}",
            root.display()
        );
    }
    assert_eq!(value("VOXID_CONFIG"), Some(None), "VOXID_CONFIG is removed");
}

#[test]
fn adr0224_i4_integration_tests_spawn_voxid_only_through_helper() {
    // Any mention outside the helper is rejected, which also covers a constant or a function
    // that hands the path to `Command::new`.
    let needle = ["CARGO_BIN_EXE", "_voxid"].concat();
    let tests_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut checked = 0;
    for entry in fs::read_dir(&tests_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension() != Some(OsStr::new("rs")) {
            continue;
        }
        checked += 1;
        assert!(
            !fs::read_to_string(&path).unwrap().contains(&needle),
            "{} must start voxid through common::isolated_voxid",
            path.display()
        );
    }
    assert!(checked > 1);
    assert!(
        fs::read_to_string(tests_dir.join("common").join("mod.rs"))
            .unwrap()
            .contains(&needle)
    );
}

/// Puts stand-ins for the service manager commands first in `PATH`; each one that is spawned
/// appends to the returned marker file.
#[cfg(unix)]
fn fake_service_managers(root: &Path) -> (std::ffi::OsString, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let bin = root.join("bin");
    let marker = root.join("spawned.log");
    fs::create_dir_all(&bin).unwrap();
    for name in ["launchctl", "systemctl", "schtasks", "reg"] {
        let path = bin.join(name);
        fs::write(
            &path,
            format!("#!/bin/sh\necho \"{name} $*\" >> '{}'\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::join_paths(
        std::iter::once(bin).chain(
            std::env::var_os("PATH")
                .iter()
                .flat_map(std::env::split_paths),
        ),
    )
    .unwrap();
    (path, marker)
}

#[test]
fn adr0224_i1_i5_a2_isolated_daemon_lifecycle_spawns_no_service_manager() {
    let root = TestRoot::new("life");
    let config = root.write_config();
    let rt = root.runtime_dir();
    #[cfg(unix)]
    let (path, marker) = fake_service_managers(&root.0);
    let kind = DaemonServiceKind::current();
    let macos = kind == DaemonServiceKind::MacOsLaunchAgent;

    let daemon = |args: &[&str]| {
        let mut command = root.voxid();
        #[cfg(unix)]
        command.env("PATH", &path);
        command
            .arg("--config")
            .arg(&config)
            .arg("daemon")
            .args(args)
            .output()
            .unwrap()
    };
    let assert_success = |args: &[&str]| {
        let out = daemon(args);
        assert!(out.status.success(), "{args:?} stderr: {}", stderr(&out));
        out
    };
    let assert_skips_launchctl = |out: &Output| {
        assert_eq!(
            stderr(out).contains("is outside the login user's LaunchAgents ("),
            macos,
            "stderr: {}",
            stderr(out)
        );
    };

    assert_skips_launchctl(&assert_success(&["install", "--no-start"]));
    assert_skips_launchctl(&assert_success(&["install"]));

    // Only macOS starts a detached daemon here; elsewhere the recorded command stands in for
    // the service manager and no daemon comes up.
    assert_success(&["start"]);
    if macos {
        wait_until("the started daemon", || daemon_answers(&rt));
    }
    assert_success(&["stop"]);
    wait_until("the daemon to exit", || !is_runtime_lock_held(&rt));

    // The restart waits for `Hello`, which only the detached daemon on macOS answers.
    let restart = daemon(&["restart"]);
    assert_eq!(
        restart.status.success(),
        macos,
        "stderr: {}",
        stderr(&restart)
    );
    assert_success(&["stop"]);
    wait_until("the restarted daemon to exit", || {
        !is_runtime_lock_held(&rt)
    });
    assert_skips_launchctl(&assert_success(&["uninstall"]));

    #[cfg(unix)]
    assert!(
        !marker.exists(),
        "spawned service manager commands:\n{}",
        fs::read_to_string(&marker).unwrap_or_default()
    );

    let home = root.0.join("home");
    let path_of = |role| {
        service_path(
            role,
            kind,
            home.join(".config").to_str(),
            home.to_str(),
            home.join("AppData").join("Roaming").to_str(),
        )
        .unwrap()
    };
    let (daemon, player) = (path_of(ServiceRole::Daemon), path_of(ServiceRole::Player));
    assert!(!daemon.exists() && !player.exists());
    let create = |role, path: &Path| {
        let args = schtasks_create_args(role, path);
        format!("schtasks {}", args.join(" "))
    };
    let create_daemon = create(ServiceRole::Daemon, &daemon);
    let create_player = create(ServiceRole::Player, &player);
    // The service of the player goes with that of the daemon (root ADR 0262).
    let expected: &[&str] = match kind {
        DaemonServiceKind::MacOsLaunchAgent => &[],
        DaemonServiceKind::LinuxSystemdUser => &[
            "systemctl --user daemon-reload",
            "systemctl --user enable voxid-player.service",
            "systemctl --user daemon-reload",
            "systemctl --user enable voxid-engine.service",
            "systemctl --user daemon-reload",
            "systemctl --user enable --now voxid-player.service",
            "systemctl --user daemon-reload",
            "systemctl --user enable --now voxid-engine.service",
            "systemctl --user start voxid-engine.service",
            "systemctl --user stop voxid-engine.service",
            "systemctl --user stop voxid-player.service",
            "systemctl --user restart voxid-engine.service",
            "systemctl --user stop voxid-engine.service",
            "systemctl --user stop voxid-player.service",
            "systemctl --user disable --now voxid-player.service",
            "systemctl --user daemon-reload",
            "systemctl --user disable --now voxid-engine.service",
            "systemctl --user daemon-reload",
        ],
        DaemonServiceKind::WindowsUserTask => &[
            &create_player,
            &create_daemon,
            &create_player,
            &create_daemon,
            "schtasks /Run /TN VoxidEngine",
            "schtasks /End /TN VoxidEngine",
            "schtasks /End /TN VoxidPlayer",
            "schtasks /End /TN VoxidEngine",
            "schtasks /Run /TN VoxidEngine",
            "schtasks /End /TN VoxidEngine",
            "schtasks /End /TN VoxidPlayer",
            "schtasks /Delete /TN VoxidPlayer /F",
            "schtasks /Delete /TN VoxidEngine /F",
        ],
    };
    let recorded = fs::read_to_string(service_command_log(&root.0)).unwrap_or_default();
    assert_eq!(recorded.lines().collect::<Vec<_>>(), expected);
}

#[cfg(unix)]
#[test]
fn adr0224_i6_headless_daemon_log_stays_under_isolated_root() {
    let root = TestRoot::new("i6");
    let config = root.write_config();
    let mut child = root
        .voxid()
        .arg("--config")
        .arg(&config)
        .args(["run", "--foreground"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();

    let log = root.0.join("logs").join("daemon.log");
    let mut log_path = None;
    wait_until("the `running headless` line", || {
        log_path = fs::read_to_string(&log).ok().and_then(|text| {
            let line = text.lines().find(|l| l.contains("running headless"))?;
            Some(PathBuf::from(line.split_once("log_path=")?.1))
        });
        log_path.is_some() || child.try_wait().unwrap().is_some()
    });
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let status = child.wait().unwrap();

    let log_path = log_path.expect("the daemon logs `running headless ... log_path=`");
    assert!(
        log_path.starts_with(&root.0),
        "log_path={}",
        log_path.display()
    );
    assert!(status.success(), "run exited with {status:?}");
}
