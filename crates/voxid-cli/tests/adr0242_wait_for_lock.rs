//! root ADR 0242: `voxid run --wait-for-lock` stays out of the running engine's way (I1) and
//! takes over when the lock is released (I2).

#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::config::{InputDevice, VoxidConfig};
use voxid::engine::{
    IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, engine_endpoint, send_ipc_request,
};

use common::isolated_voxid;

/// Upper bound of a wait that normally ends within seconds; generous for busy CI machines.
const TIMEOUT: Duration = Duration::from_secs(60);
const NOTICE: &str = "voxid: audio engine is already running; waiting for it to exit";

struct TestRoot(PathBuf);

impl TestRoot {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let dir =
            std::env::temp_dir().join(format!("vx242-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn config(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Starts `voxid run`. `name` separates the config, log, and shared memory files of the
    /// daemons that share this root's runtime directory.
    fn spawn(&self, name: &str, flags: &[&str]) -> Daemon {
        let mut child = isolated_voxid(&self.0)
            .env("VOXID_LOG_DIR", self.log_dir(name))
            .env("VOXID_TEST_SHM_FILE", self.0.join(format!("{name}.shm")))
            .env(
                "VOXID_TELEMETRY_SHM_NAME",
                format!("file:{}", self.0.join(format!("{name}.tel")).display()),
            )
            .arg("--config")
            .arg(self.config(name))
            .args(["run", "--foreground"])
            .args(flags)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (tx, stderr) = channel();
        let pipe = BufReader::new(child.stderr.take().unwrap());
        std::thread::spawn(move || {
            for line in pipe.lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
        Daemon { child, stderr }
    }

    fn log_dir(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}-logs"))
    }

    fn runtime_dir(&self) -> PathBuf {
        self.0.join("rt")
    }

    /// Input ids of the engine that answers, or `None` when none does.
    fn engine_inputs(&self) -> Option<Vec<String>> {
        match self.request(&IpcRequest::GetConfig) {
            Some(IpcResponse::Config(config)) => {
                Some(config.inputs.iter().map(|i| i.id.clone()).collect())
            }
            _ => None,
        }
    }

    fn request(&self, request: &IpcRequest) -> Option<IpcResponse> {
        let endpoint = engine_endpoint(&self.runtime_dir());
        let hello = IpcRequest::Hello {
            protocol_version: IPC_PROTOCOL_VERSION,
        };
        send_ipc_request(&endpoint, &hello).ok()?;
        send_ipc_request(&endpoint, request).ok()
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Daemon {
    child: Child,
    stderr: Receiver<String>,
}

impl Daemon {
    fn wait_for_notice(&self) {
        let line = self.stderr.recv_timeout(TIMEOUT).expect("a waiting notice");
        assert_eq!(line, NOTICE);
    }

    fn is_running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    fn wait_exit(&mut self) -> ExitStatus {
        let mut status = None;
        wait_until("the daemon to exit", || {
            status = self.child.try_wait().unwrap();
            status.is_some()
        });
        status.unwrap()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Writes a config whose only input is `input`, disabled so that no device is opened.
fn write_config(path: &Path, input: &str) {
    let mut config = VoxidConfig::default();
    let mut device = InputDevice::new(input, input);
    device.enabled = false;
    config.inputs.push(device);
    voxid::fs::save_config(path, &config).unwrap();
}

fn takes_over_after(label: &str, end_first: impl FnOnce(&TestRoot, &mut Daemon)) {
    let root = TestRoot::new(label);
    write_config(&root.config("first"), "first");
    let mut first = root.spawn("first", &[]);
    wait_until("the first engine", || root.engine_inputs().is_some());

    // The config file is missing until the wait has begun: it is read only after the wait.
    let mut waiting = root.spawn("second", &["--wait-for-lock"]);
    waiting.wait_for_notice();
    // Longer than two polls of the lock.
    std::thread::sleep(Duration::from_millis(2_500));
    assert!(waiting.is_running());
    assert!(!root.log_dir("second").exists(), "the log is not opened");
    assert!(!root.0.join("second.shm").exists());
    assert!(!root.0.join("second.tel").exists());
    assert_eq!(root.engine_inputs().unwrap(), ["first"]);
    write_config(&root.config("second"), "second");

    end_first(&root, &mut first);
    first.wait_exit();

    wait_until("the takeover", || {
        root.engine_inputs().is_some_and(|ids| ids == ["second"])
    });
    root.request(&IpcRequest::Shutdown);
    assert!(waiting.wait_exit().success());
    let repeated = waiting
        .stderr
        .iter()
        .filter(|line| line.contains("waiting for it to exit"))
        .count();
    assert_eq!(repeated, 0, "the notice is printed once");
}

#[test]
fn adr0242_i1_i2_waiting_daemon_takes_over_after_shutdown() {
    takes_over_after("stop", |root, _| {
        root.request(&IpcRequest::Shutdown);
    });
}

#[test]
fn adr0242_i1_i2_waiting_daemon_takes_over_after_kill() {
    takes_over_after("kill", |_, first| first.child.kill().unwrap());
}

#[test]
fn adr0242_i2_free_lock_starts_without_a_notice() {
    let root = TestRoot::new("free");
    write_config(&root.config("only"), "only");
    let mut daemon = root.spawn("only", &["--wait-for-lock"]);
    wait_until("the engine", || root.engine_inputs().is_some());
    root.request(&IpcRequest::Shutdown);
    assert!(daemon.wait_exit().success());
    assert!(daemon.stderr.iter().all(|line| line != NOTICE));
}

#[test]
fn adr0242_i2_config_missing_after_the_wait_fails_without_creating_it() {
    let root = TestRoot::new("noconf");
    write_config(&root.config("first"), "first");
    let mut first = root.spawn("first", &[]);
    wait_until("the first engine", || root.engine_inputs().is_some());
    write_config(&root.config("second"), "second");
    let mut waiting = root.spawn("second", &["--wait-for-lock"]);
    waiting.wait_for_notice();
    fs::remove_file(root.config("second")).unwrap();

    root.request(&IpcRequest::Shutdown);
    first.wait_exit();
    assert!(!waiting.wait_exit().success());
    let errors: Vec<String> = waiting.stderr.iter().collect();
    assert!(
        errors.iter().any(|line| line.contains("does not exist")),
        "{errors:?}"
    );
    assert!(!root.config("second").exists());
}

#[cfg(unix)]
#[test]
fn adr0242_i1_stop_signal_ends_the_wait_with_success() {
    let root = TestRoot::new("signal");
    write_config(&root.config("first"), "first");
    let _first = root.spawn("first", &[]);
    wait_until("the first engine", || root.engine_inputs().is_some());
    let mut waiting = root.spawn("second", &["--wait-for-lock"]);
    waiting.wait_for_notice();
    let _ = std::process::Command::new("kill")
        .args(["-TERM", &waiting.child.id().to_string()])
        .status();
    assert!(waiting.wait_exit().success());
    assert_eq!(root.engine_inputs().unwrap(), ["first"]);
}

#[test]
fn adr0242_i3_only_one_of_two_waiting_daemons_takes_over() {
    let root = TestRoot::new("two");
    for name in ["first", "a", "b"] {
        write_config(&root.config(name), name);
    }
    let mut first = root.spawn("first", &[]);
    wait_until("the first engine", || root.engine_inputs().is_some());
    let mut a = root.spawn("a", &["--wait-for-lock"]);
    let mut b = root.spawn("b", &["--wait-for-lock"]);
    a.wait_for_notice();
    b.wait_for_notice();

    root.request(&IpcRequest::Shutdown);
    first.wait_exit();
    let mut winner = Vec::new();
    wait_until("one takeover", || {
        winner = root.engine_inputs().unwrap_or_default();
        winner == ["a"] || winner == ["b"]
    });
    std::thread::sleep(Duration::from_millis(2_500));
    assert_eq!(root.engine_inputs().unwrap(), winner);
    assert!(a.is_running() && b.is_running());
    let loser = if winner == ["a"] { "b" } else { "a" };
    assert!(!root.log_dir(loser).exists(), "{loser} still waits");
}
