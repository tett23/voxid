//! root ADR 0260: `voxid daemon restart` waits for a daemon that is still starting.
//!
//! The daemon opens the file of a BGM track while it starts. Here that is a FIFO, whose opening
//! waits for a writer, so the test decides when the start goes on.

#![cfg(unix)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use voxid::config::{AudioTrackConfig, InputDevice, InputSourceKind, VoxidConfig};
use voxid::engine::{
    DaemonPhase, EngineStateFile, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse,
    PersistentIpcClient, RuntimeLock, daemon_phase, engine_endpoint, engine_state_path,
    is_runtime_lock_held, lock_file_path, send_ipc_request, starting_daemon_pid,
};

use common::{isolated_voxid, service_command_log};

/// Longest wait for something that a busy machine delays; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(100);

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Temporary root that shuts its daemon down when the test ends.
struct TestRoot(PathBuf);

impl TestRoot {
    /// `is_held` makes the start wait for [`Self::let_start`].
    fn new(is_held: bool) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = Self(std::env::temp_dir().join(format!("vx260-{}-{n}", std::process::id())));
        let _ = fs::remove_dir_all(&root.0);
        fs::create_dir_all(&root.0).unwrap();
        let mut cfg = VoxidConfig::default();
        if is_held {
            let made = Command::new("mkfifo").arg(root.fifo()).status().unwrap();
            assert!(made.success());
            cfg.bgm_deck.tracks.push(AudioTrackConfig {
                id: "held".to_string(),
                name: "Held".to_string(),
                path: root.fifo().display().to_string(),
                playback_mode: Default::default(),
            });
            let mut deck = InputDevice::new("bgm", "BGM");
            deck.source_kind = InputSourceKind::BgmDeck;
            cfg.inputs.push(deck);
        }
        voxid::fs::save_config(&root.0.join("config.toml"), &cfg).unwrap();
        root
    }

    fn fifo(&self) -> PathBuf {
        self.0.join("held.wav")
    }

    fn runtime_dir(&self) -> PathBuf {
        self.0.join("rt")
    }

    fn voxid(&self) -> Command {
        let mut command = isolated_voxid(&self.0);
        command
            .env(
                "VOXID_TELEMETRY_SHM_NAME",
                format!("file:{}", self.0.join("telemetry.shm").display()),
            )
            .arg("--config")
            .arg(self.0.join("config.toml"));
        command
    }

    fn start_daemon(&self) -> Daemon {
        let child = self
            .voxid()
            .args(["run", "--foreground"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let daemon = Daemon(child);
        self.wait_for(DaemonPhase::Starting);
        daemon
    }

    /// Runs `daemon restart` on another thread, which also reads its output.
    fn restart(&self) -> Receiver<Output> {
        let (done, output) = std::sync::mpsc::channel();
        let mut command = self.voxid();
        command.args(["daemon", "restart"]);
        std::thread::spawn(move || done.send(command.output().unwrap()));
        output
    }

    fn wait_for(&self, phase: DaemonPhase) {
        self.wait_until(&format!("{phase:?}"), || {
            daemon_phase(&self.runtime_dir()) == phase
        });
    }

    fn wait_until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done() {
            assert!(Instant::now() < deadline, "{what} never happens");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Lets every daemon that opens the file go on, now and later.
    fn let_start(&self) {
        let fifo = self.fifo();
        std::thread::spawn(move || {
            while fifo.exists() {
                // Waits for a reader, which sees an empty file after the drop. The thread may stay
                // here until the test process ends.
                drop(fs::File::options().write(true).open(&fifo));
                std::thread::sleep(Duration::from_millis(10));
            }
        });
    }

    fn holder_pid(&self) -> u32 {
        let text = fs::read_to_string(lock_file_path(&self.runtime_dir())).unwrap();
        text.trim().parse().unwrap()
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
        self.let_start();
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

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The restart sends neither `Shutdown` nor a service command, and the same process stays.
#[test]
fn adr0260_i1_restart_waits_for_the_starting_daemon() {
    let root = TestRoot::new(true);
    let mut daemon = root.start_daemon();
    let output = root.restart();
    std::thread::sleep(Duration::from_secs(8));
    assert!(output.try_recv().is_err(), "the restart did not wait");
    assert_eq!(
        starting_daemon_pid(&root.runtime_dir()),
        Some(daemon.0.id())
    );

    root.let_start();
    let out = output.recv_timeout(PATIENCE).unwrap();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{stderr}");
    assert_eq!(stdout, "already started; not restarted\n");
    assert_eq!(
        stderr,
        format!(
            "voxid: the daemon (PID {}) is still starting; waiting for it\n",
            daemon.0.id()
        )
    );
    assert!(root.daemon_answers());
    assert_eq!(root.holder_pid(), daemon.0.id());
    assert_eq!(daemon.0.try_wait().unwrap(), None);
    assert!(!service_command_log(&root.0).exists());
}

/// A daemon that has started, one without `engine.state`, and one that starts for too long are
/// replaced as before.
#[test]
fn adr0260_i3_other_daemons_are_replaced() {
    for change in ["none", "no state", "overdue"] {
        let root = TestRoot::new(false);
        let mut first = root
            .voxid()
            .args(["run", "--foreground"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let first_pid = first.id();
        root.wait_for(DaemonPhase::Ready);
        let state_path = engine_state_path(&root.runtime_dir());
        match change {
            "no state" => fs::remove_file(&state_path).unwrap(),
            "overdue" => {
                let state = fs::read_to_string(&state_path).unwrap();
                fs::write(&state_path, state.replace("ready", "starting")).unwrap();
                let long_ago = std::time::SystemTime::now() - Duration::from_secs(120);
                let file = fs::File::options().write(true).open(&state_path).unwrap();
                file.set_modified(long_ago).unwrap();
            }
            _ => {}
        }
        // Reaps the first daemon, so that its PID disappears when it exits.
        let reaper = std::thread::spawn(move || first.wait());
        let out = root.restart().recv_timeout(PATIENCE).unwrap();
        assert!(out.status.success(), "{change}: {}", text(&out.stderr));
        assert_eq!(text(&out.stdout), "restarted\n", "{change}");
        reaper.join().unwrap().unwrap();
        assert!(root.daemon_answers(), "{change}");
        assert_ne!(root.holder_pid(), first_pid, "{change}");
    }
}

/// The daemon that the restart waits for dies, so the restart starts one.
#[test]
fn adr0260_i3_restart_goes_on_when_the_starting_daemon_dies() {
    let root = TestRoot::new(true);
    let daemon = root.start_daemon();
    let old_pid = daemon.0.id();
    let output = root.restart();
    std::thread::sleep(Duration::from_secs(2));
    drop(daemon);
    // Its `engine.state` is left over.
    assert!(engine_state_path(&root.runtime_dir()).exists());
    root.let_start();
    let out = output.recv_timeout(PATIENCE).unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "restarted\n");
    assert!(root.daemon_answers());
    assert_ne!(root.holder_pid(), old_pid);
}

/// A daemon whose start takes longer than the wait for its answer is not a failure.
#[test]
fn adr0260_a3_restart_reports_success_after_a_long_start() {
    let root = TestRoot::new(true);
    let output = root.restart();
    root.wait_for(DaemonPhase::Starting);
    std::thread::sleep(Duration::from_secs(11));
    assert!(output.try_recv().is_err());
    root.let_start();
    let out = output.recv_timeout(PATIENCE).unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), "restarted\n");
    assert!(root.daemon_answers());
}

/// A leftover of a killed daemon does not describe the holder that came after it.
#[test]
fn adr0260_i2_leftover_state_does_not_describe_the_next_holder() {
    let root = TestRoot::new(true);
    drop(root.start_daemon());
    let dir = root.runtime_dir();
    assert_eq!(daemon_phase(&dir), DaemonPhase::NotRunning);
    let _lock = RuntimeLock::acquire(&dir).unwrap();
    assert_eq!(daemon_phase(&dir), DaemonPhase::Unknown);
    assert_eq!(starting_daemon_pid(&dir), None);
    let _state = EngineStateFile::starting(&dir);
    assert_eq!(starting_daemon_pid(&dir), Some(std::process::id()));
}

/// Saves the configuration with another gain, as the GUI does before it asks the daemon.
fn save_gain(root: &TestRoot, gain_db: f32) {
    let path = root.0.join("config.toml");
    let mut cfg = voxid::fs::load_config(&path).unwrap().unwrap();
    cfg.inputs[0].gain_db = gain_db;
    voxid::fs::save_config(&path, &cfg).unwrap();
}

fn gain_of_daemon(root: &TestRoot) -> f32 {
    let endpoint = engine_endpoint(&root.runtime_dir());
    let mut client =
        PersistentIpcClient::new(endpoint).with_timeouts(PATIENCE, Duration::from_secs(5));
    match client.send(&IpcRequest::GetConfig) {
        Ok(IpcResponse::Config(cfg)) => cfg.inputs[0].gain_db,
        other => panic!("{other:?}"),
    }
}

/// The GUI takes over what `GetConfig` returns, so an older configuration would undo the save.
#[test]
fn adr0260_i5_first_answer_has_the_config_saved_during_the_start() {
    let root = TestRoot::new(true);
    let _daemon = root.start_daemon();
    save_gain(&root, -7.0);
    std::thread::scope(|scope| {
        // Waits in the socket until the daemon is ready.
        let gain = scope.spawn(|| gain_of_daemon(&root));
        std::thread::sleep(Duration::from_millis(300));
        root.let_start();
        assert_eq!(gain.join().unwrap(), -7.0);
    });
    // The same right after the start, when the file changes between two questions.
    for gain_db in [-8.0, -9.0, -10.0] {
        save_gain(&root, gain_db);
        assert_eq!(gain_of_daemon(&root), gain_db);
    }
}
