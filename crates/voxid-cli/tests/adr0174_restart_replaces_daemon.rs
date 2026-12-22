//! root ADR 0174 section 3: on every OS, `voxid daemon restart` without a service stops the
//! running daemon, starts another one, and fails when the running one does not exit.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::engine::{
    IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, RuntimeLock, engine_endpoint,
    is_runtime_lock_held, send_ipc_request,
};

use common::isolated_voxid;

/// Temporary root that shuts its daemon down when the test ends.
struct TestRoot(PathBuf);

impl TestRoot {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let dir =
            std::env::temp_dir().join(format!("vx174-{label}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        voxid::fs::save_config(
            &dir.join("config.toml"),
            &voxid::config::VoxidConfig::default(),
        )
        .unwrap();
        Self(dir)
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
            .arg(self.0.join("config.toml"));
        command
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

#[test]
fn adr0174_restart_without_a_service_replaces_the_running_daemon() {
    let root = TestRoot::new("replace");
    let mut first = root
        .voxid()
        .args(["run", "--foreground"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let first_pid = first.id();
    // Reaps the first daemon, so that its PID disappears on Unix when it exits.
    let (exited, first_exit) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = first.wait();
        // The handle keeps Windows from giving the PID to another process.
        let _ = exited.send(first);
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    while !root.daemon_answers() {
        assert!(Instant::now() < deadline, "the first daemon did not start");
        std::thread::sleep(Duration::from_millis(50));
    }

    // `output` reads the pipes to the end, so it also proves that the daemon does not hold them.
    let (done, output) = std::sync::mpsc::channel();
    let mut restart = root.voxid();
    restart.args(["daemon", "restart"]);
    std::thread::spawn(move || done.send(restart.output()));
    let out = output
        .recv_timeout(Duration::from_secs(60))
        .expect("the restart command did not return")
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let first = first_exit
        .recv_timeout(Duration::from_secs(10))
        .expect("the first daemon is still running");
    // The first process is gone, so another process answers.
    assert!(root.daemon_answers());
    // The lock file of a running daemon is readable only on Unix.
    #[cfg(unix)]
    {
        let pid = fs::read_to_string(voxid::engine::lock_file_path(&root.runtime_dir())).unwrap();
        assert_ne!(pid.trim(), first_pid.to_string());
    }
    #[cfg(not(unix))]
    let _ = first_pid;
    drop(first);
}

#[test]
fn adr0174_restart_fails_when_the_running_engine_does_not_exit() {
    let root = TestRoot::new("stuck");
    let lock = RuntimeLock::acquire(&root.runtime_dir()).unwrap();

    let out = root.voxid().args(["daemon", "restart"]).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    if cfg!(windows) {
        assert!(stderr.contains("did not exit"), "{stderr}");
    }
    assert!(!root.daemon_answers());
    // On a busy machine the new daemon may start only now. Without the file it exits instead of
    // taking the released lock and running on after the test.
    fs::remove_file(root.0.join("config.toml")).unwrap();
    drop(lock);
}
