//! root ADR 0244: `voxid daemon restart` without `config.toml` either fails before it stops
//! the daemon (I1) or restarts it with the defaults (I2), and never creates the file (I4).

#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::engine::{
    IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, engine_endpoint, is_runtime_lock_held,
    lock_file_path, send_ipc_request,
};

use common::{isolated_voxid, service_command_log};

const TIMEOUT: Duration = Duration::from_secs(60);

/// Temporary root that shuts its daemon down when the test ends.
struct TestRoot(PathBuf);

impl TestRoot {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let dir =
            std::env::temp_dir().join(format!("vx244-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(dir.join("conf")).unwrap();
        Self(dir)
    }

    fn config(&self) -> PathBuf {
        self.0.join("conf").join("config.toml")
    }

    fn runtime_dir(&self) -> PathBuf {
        self.0.join("rt")
    }

    fn voxid(&self) -> Command {
        let mut command = isolated_voxid(&self.0);
        command
            .env("VOXID_TEST_SHM_FILE", self.0.join("audio.shm"))
            .env(
                "VOXID_TELEMETRY_SHM_NAME",
                format!("file:{}", self.0.join("telemetry.shm").display()),
            )
            .arg("--config")
            .arg(self.config());
        command
    }

    /// Starts a daemon without a config file and returns its PID.
    fn start_daemon(&self) -> u32 {
        let mut child = self
            .voxid()
            .args(["run", "--foreground", "--allow-missing-config"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        // Reaps the daemon, so that its PID disappears when it exits.
        std::thread::spawn(move || child.wait());
        wait_until("the first daemon", || self.answering_pid() == Some(pid));
        pid
    }

    fn restart(&self, flags: &[&str]) -> Output {
        self.voxid()
            .args(["daemon", "restart"])
            .args(flags)
            .output()
            .unwrap()
    }

    /// PID in the lock file while a daemon answers `Hello`.
    fn answering_pid(&self) -> Option<u32> {
        let hello = IpcRequest::Hello {
            protocol_version: IPC_PROTOCOL_VERSION,
        };
        match send_ipc_request(engine_endpoint(&self.runtime_dir()), &hello) {
            Ok(IpcResponse::Hello { .. }) => {
                fs::read_to_string(lock_file_path(&self.runtime_dir()))
                    .ok()?
                    .trim()
                    .parse()
                    .ok()
            }
            _ => None,
        }
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = send_ipc_request(engine_endpoint(&self.runtime_dir()), &IpcRequest::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(10);
        while is_runtime_lock_held(&self.runtime_dir()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Installs the service definition, then forgets the commands recorded for it.
fn install_service(root: &TestRoot) {
    let out = root
        .voxid()
        .args(["daemon", "install", "--no-start"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let _ = fs::remove_file(service_command_log(&root.0));
}

fn assert_no_service_command(root: &Path) {
    assert!(
        !service_command_log(root).exists(),
        "{}",
        fs::read_to_string(service_command_log(root)).unwrap_or_default()
    );
}

#[test]
fn adr0244_i1_i4_restart_without_the_flag_keeps_the_daemon() {
    let root = TestRoot::new("noflag");
    install_service(&root);
    let pid = root.start_daemon();

    let out = root.restart(&[]);
    assert!(!out.status.success());
    assert_eq!(
        stderr(&out),
        format!(
            "error: config file {} does not exist\n",
            root.config().display()
        )
    );
    assert_eq!(root.answering_pid(), Some(pid));
    assert_no_service_command(&root.0);
    assert!(!root.config().exists());
}

#[test]
fn adr0244_i1_unreadable_config_directory_keeps_the_daemon() {
    let root = TestRoot::new("noaccess");
    install_service(&root);
    let pid = root.start_daemon();
    let conf = root.0.join("conf");
    fs::set_permissions(&conf, fs::Permissions::from_mode(0o000)).unwrap();

    let results = [root.restart(&[]), root.restart(&["--allow-missing-config"])];
    let answering = root.answering_pid();
    fs::set_permissions(&conf, fs::Permissions::from_mode(0o700)).unwrap();
    for out in &results {
        assert!(!out.status.success());
        assert!(
            stderr(out).contains("cannot check config file"),
            "{}",
            stderr(out)
        );
    }
    assert_eq!(answering, Some(pid));
    assert_no_service_command(&root.0);
}

#[test]
fn adr0244_i2_i4_restart_with_the_flag_replaces_or_starts_the_daemon() {
    let root = TestRoot::new("flag");
    install_service(&root);
    let first = root.start_daemon();

    let out = root.restart(&["--allow-missing-config"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let second = root.answering_pid().expect("a restarted daemon");
    assert_ne!(second, first);

    // The same command brings back a daemon that has already stopped.
    let _ = send_ipc_request(engine_endpoint(&root.runtime_dir()), &IpcRequest::Shutdown);
    wait_until("the daemon to stop", || {
        !is_runtime_lock_held(&root.runtime_dir())
    });
    let out = root.restart(&["--allow-missing-config"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_ne!(root.answering_pid().expect("a daemon"), second);

    assert_no_service_command(&root.0);
    assert!(!root.config().exists());
}

#[test]
fn adr0244_i3_existing_config_is_used_with_the_flag() {
    let root = TestRoot::new("exists");
    let first = root.start_daemon();
    let mut config = voxid::config::VoxidConfig::default();
    let mut input = voxid::config::InputDevice::new("saved", "Saved");
    input.enabled = false;
    config.inputs.push(input);
    voxid::fs::save_config(&root.config(), &config).unwrap();

    let out = root.restart(&["--allow-missing-config"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_ne!(root.answering_pid().expect("a daemon"), first);
    match send_ipc_request(engine_endpoint(&root.runtime_dir()), &IpcRequest::GetConfig) {
        Ok(IpcResponse::Config(running)) => {
            assert!(running.inputs.iter().any(|input| input.id == "saved"));
        }
        other => panic!("{other:?}"),
    }
}
