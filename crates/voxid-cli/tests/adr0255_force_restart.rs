//! root ADR 0255: `voxid daemon restart` tells that the old daemon did not exit, and `--force`
//! ends it. Every process that these tests stop or end was started by them.

#![cfg(any(unix, windows))]

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use voxid::driver::{EXIT_IOERR, EXIT_TEMPFAIL};
use voxid::engine::{
    DaemonPhase, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, LockHolder, daemon_phase,
    engine_endpoint, engine_state_path, is_runtime_lock_held, send_ipc_request,
};

use common::{isolated_voxid, service_command_log};

/// Longest wait for something that a busy machine delays; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(100);

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TestRoot(PathBuf);

impl TestRoot {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = Self(std::env::temp_dir().join(format!("vx255-{}-{n}", std::process::id())));
        let _ = fs::remove_dir_all(&root.0);
        fs::create_dir_all(&root.0).unwrap();
        voxid::fs::save_config(
            &root.0.join("config.toml"),
            &voxid::config::VoxidConfig::default(),
        )
        .unwrap();
        root
    }

    fn runtime_dir(&self) -> PathBuf {
        self.0.join("rt")
    }

    /// `name` separates the shared memory of the daemons that share the runtime directory.
    fn voxid(&self, name: &str) -> Command {
        let mut command = isolated_voxid(&self.0);
        command
            .env("VOXID_TEST_SHM_FILE", self.0.join(format!("{name}.shm")))
            .env(
                "VOXID_TELEMETRY_SHM_NAME",
                format!("file:{}", self.0.join(format!("{name}.tel")).display()),
            )
            .arg("--config")
            .arg(self.0.join("config.toml"));
        command
    }

    fn spawn(&self, name: &str, flags: &[&str]) -> Daemon {
        Daemon(
            self.voxid(name)
                .args(["run", "--foreground"])
                .args(flags)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn start_daemon(&self) -> Daemon {
        let daemon = self.spawn("first", &[]);
        self.wait_until("the daemon starts", || {
            daemon_phase(&self.runtime_dir()) == DaemonPhase::Ready
        });
        assert_eq!(self.holder(), Some(daemon.0.id()));
        daemon
    }

    fn restart(&self, flags: &[&str]) -> Output {
        self.voxid("new")
            .args(["daemon", "restart"])
            .args(flags)
            .output()
            .unwrap()
    }

    fn holder(&self) -> Option<u32> {
        LockHolder::find(&self.runtime_dir()).and_then(|holder| holder.pid)
    }

    fn daemon_answers(&self) -> bool {
        let hello = IpcRequest::Hello {
            protocol_version: IPC_PROTOCOL_VERSION,
        };
        matches!(
            send_ipc_request(engine_endpoint(&self.runtime_dir()), &hello),
            Ok(IpcResponse::Hello { .. })
        )
    }

    fn wait_until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done() {
            assert!(Instant::now() < deadline, "{what}: never");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = send_ipc_request(engine_endpoint(&self.runtime_dir()), &IpcRequest::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(20);
        while is_runtime_lock_held(&self.runtime_dir()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A daemon that the test started, and that it kills if it still runs.
struct Daemon(Child);

impl Daemon {
    /// Stops every thread, so that the daemon keeps the lock and answers nothing.
    #[cfg(unix)]
    fn hang(&self) {
        let stopped = Command::new("kill")
            .args(["-STOP", &self.0.id().to_string()])
            .status()
            .unwrap();
        assert!(stopped.success());
    }

    #[cfg(windows)]
    fn hang(&self) {
        use std::os::windows::io::AsRawHandle;

        #[link(name = "ntdll")]
        unsafe extern "system" {
            fn NtSuspendProcess(process: *mut std::ffi::c_void) -> i32;
        }
        // SAFETY: The handle is that of a child, and is open for the lifetime of `self`.
        assert_eq!(unsafe { NtSuspendProcess(self.0.as_raw_handle()) }, 0);
    }

    fn is_running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn code(output: &Output) -> Option<u8> {
    output.status.code().and_then(|code| code.try_into().ok())
}

#[test]
fn adr0255_i1_i4_restart_without_force_keeps_the_hung_daemon() {
    let root = TestRoot::new();
    let mut daemon = root.start_daemon();
    daemon.hang();
    let pid = daemon.0.id();
    let out = root.restart(&[]);
    assert_eq!(code(&out), Some(EXIT_TEMPFAIL), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "");
    assert_eq!(
        text(&out.stderr).trim_end(),
        format!(
            "error: the running daemon (PID {pid}) did not exit; run `voxid daemon restart --force` to end it (a running recording can lose up to about 5 seconds at its end)"
        )
    );
    assert!(daemon.is_running());
    assert_eq!(root.holder(), Some(pid));
    assert!(!service_command_log(&root.0).exists());
}

/// `A2`: the CI runs this on Windows too.
#[test]
fn adr0255_a2_force_replaces_the_hung_daemon() {
    let root = TestRoot::new();
    let mut daemon = root.start_daemon();
    daemon.hang();
    let pid = daemon.0.id();
    let out = root.restart(&["--force"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout).trim_end(), "restarted");
    assert_eq!(
        text(&out.stderr).trim_end(),
        format!("voxid: the daemon (PID {pid}) did not exit; ending it")
    );
    assert!(!daemon.is_running());
    assert!(root.daemon_answers());
    assert_ne!(root.holder(), Some(pid));
}

#[test]
fn adr0255_i2_force_ends_no_daemon_that_exits_and_works_without_one() {
    let root = TestRoot::new();
    let mut daemon = root.start_daemon();
    let out = root.restart(&["--force"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), "");
    let status = daemon.0.wait().unwrap();
    assert!(status.success(), "it exited by itself: {status}");
    assert!(root.daemon_answers());

    let root = TestRoot::new();
    let out = root.restart(&["--force"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), "");
    assert!(root.daemon_answers());
}

/// The hung daemon dies during the wait. Either the waiting daemon or the restart can acquire
/// the free lock first, depending on scheduling.
#[test]
fn adr0255_i2_force_restarts_after_the_hung_daemon_exits() {
    // Windows starts none while the lock is held.
    if cfg!(windows) {
        return;
    }
    let root = TestRoot::new();
    let daemon = root.start_daemon();
    let old_pid = daemon.0.id();
    let mut waiting = root.spawn("waiting", &["--wait-for-lock"]);
    daemon.hang();
    std::thread::scope(|scope| {
        let restart = scope.spawn(|| root.restart(&["--force"]));
        std::thread::sleep(Duration::from_secs(1));
        drop(daemon);
        let out = restart.join().unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(text(&out.stderr), "");
    });
    assert!(waiting.is_running());
    assert_ne!(root.holder(), Some(old_pid));
    assert!(root.daemon_answers());
}

#[test]
fn adr0255_i3_force_ends_nobody_that_it_cannot_confirm() {
    let other_root = TestRoot::new();
    let mut other = other_root.start_daemon();
    let other_state = fs::read(engine_state_path(&other_root.runtime_dir())).unwrap();

    for change in ["no state", "another start", "another process"] {
        // Windows cannot read the lock file, so `engine.state` alone names the holder there.
        if change == "another process" && cfg!(windows) {
            continue;
        }
        let root = TestRoot::new();
        let mut daemon = root.start_daemon();
        daemon.hang();
        let state_path = engine_state_path(&root.runtime_dir());
        match change {
            "no state" => fs::remove_file(&state_path).unwrap(),
            "another start" => {
                let mut state: serde_json::Value =
                    serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
                let started = state["process_started"].as_u64().unwrap();
                state["process_started"] = (started + 1).into();
                fs::write(&state_path, state.to_string()).unwrap();
            }
            _ => fs::write(&state_path, &other_state).unwrap(),
        }
        let out = root.restart(&["--force"]);
        let stderr = text(&out.stderr);
        assert_eq!(code(&out), Some(EXIT_IOERR), "{change}: {stderr}");
        assert!(
            stderr.starts_with("error: did not end "),
            "{change}: {stderr}"
        );
        assert!(daemon.is_running(), "{change}");
        assert!(other.is_running(), "{change}");
        assert!(is_runtime_lock_held(&root.runtime_dir()), "{change}");
        // The holder is still the first daemon, so no other one has started.
        drop(daemon);
        assert!(!is_runtime_lock_held(&root.runtime_dir()), "{change}");
    }
}

/// The GUI passes the process that its prompt has shown.
#[test]
fn adr0255_i3_another_daemon_than_the_confirmed_one_is_left_alone() {
    let root = TestRoot::new();
    let mut daemon = root.start_daemon();
    let holder = LockHolder::find(&root.runtime_dir()).unwrap();
    let identity = holder.identity.unwrap();
    for other in [
        format!("{}:{}", identity.pid, identity.started + 1),
        format!("{}:{}", identity.pid + 1, identity.started),
        "unknown".to_string(),
    ] {
        let out = root.restart(&["--force", "--expect-daemon", &other]);
        let stderr = text(&out.stderr);
        assert_eq!(code(&out), Some(EXIT_IOERR), "{other}: {stderr}");
        assert!(stderr.contains("another daemon"), "{other}: {stderr}");
        assert!(daemon.is_running(), "{other}");
        assert!(root.daemon_answers(), "{other}: it was not told to exit");
    }

    daemon.hang();
    let out = root.restart(&[
        "--force",
        "--expect-daemon",
        &format!("{}:{}", identity.pid, identity.started),
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!daemon.is_running());
    assert!(root.daemon_answers());
}
