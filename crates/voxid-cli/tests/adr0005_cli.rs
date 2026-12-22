//! CLI and local IPC integration tests for ADR 0005
//! (docs/adr/0005-audio-engine-runtime-and-control-plane.md).

mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::isolated_voxid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "voxid-adr0005-cli-{label}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn voxid(runtime_dir: &Path) -> Command {
    let mut command = isolated_voxid(runtime_dir);
    command.env("VOXID_RUNTIME_DIR", runtime_dir);
    command
}

fn run_with_config(runtime_dir: &Path, config: &Path, args: &[&str]) -> Output {
    voxid(runtime_dir)
        .arg("--config")
        .arg(config)
        .args(args)
        .output()
        .expect("run voxid")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .replace("Usage: voxid.exe ", "Usage: voxid ")
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "status {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_failure(output: &Output) {
    assert!(
        !output.status.success(),
        "expected failure\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

const VALID_CONFIG: &str = r#"schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 128

[[inputs]]
id = "mic-main"
name = "Main Mic"
enabled = true
gain_db = 0.0
pan = 0.0
mute = false
solo = false
phase_invert = false
delay_ms = 0.0
bypass = false

[[outputs]]
id = "obs"
name = "OBS"
enabled = true
gain_db = 0.0
mute = false

[[sends]]
input_id = "mic-main"
output_id = "obs"
level_db = 0.0
tap = "post_fader"
enabled = true
"#;

const SNAPSHOT_ALT: &str = r#"schema_version = 1
id = "live"
name = "Live"

[[inputs]]
id = "mic-main"
name = "Main Mic"
enabled = true
gain_db = -3.0
pan = 0.0
mute = false
solo = false
phase_invert = false
delay_ms = 0.0
bypass = false

[[outputs]]
id = "obs"
name = "OBS"
enabled = true
gain_db = 0.0
mute = false

[[sends]]
input_id = "mic-main"
output_id = "obs"
level_db = 0.0
tap = "post_fader"
enabled = true
"#;

#[test]
fn adr0005_cli_help_outputs() {
    let dir = TempDir::new("help");

    let run_help = voxid(dir.path()).args(["run", "--help"]).output().unwrap();
    assert_success(&run_help);
    assert_eq!(
        stdout(&run_help),
        "\
Run the headless audio routing daemon

Usage: voxid run [OPTIONS]

Options:
      --foreground            Keep the audio engine attached to the foreground terminal
      --allow-missing-config  Start with the default configuration in memory when config.toml is missing (the file is not created)
      --wait-for-lock         Wait until no other audio engine is running instead of failing (used by the OS service)
  -h, --help                  Print help
"
    );

    let monitor_help = voxid(dir.path())
        .args(["monitor", "--help"])
        .output()
        .unwrap();
    assert_success(&monitor_help);
    assert_eq!(
        stdout(&monitor_help),
        "\
Manage physical monitor output device

Usage: voxid monitor <COMMAND>

Commands:
  set    Set the physical monitor output device
  clear  Disable physical monitor output

Options:
  -h, --help  Print help
"
    );

    let bus_help = voxid(dir.path()).args(["bus", "--help"]).output().unwrap();
    assert_success(&bus_help);
    assert_eq!(
        stdout(&bus_help),
        "\
Manage output bus routing and monitoring

Usage: voxid bus <COMMAND>

Commands:
  gain     Set output bus master gain in dB
  mute     Mute an output bus
  unmute   Unmute an output bus
  monitor  Toggle monitor routing for an output bus

Options:
  -h, --help  Print help
"
    );
}

#[cfg(unix)]
#[test]
fn adr0005_i6_a4_ipc_cli_updates_live_engine_and_config() {
    let dir = TempDir::new("ipc");
    let rt_dir = dir.path().join("runtime");
    fs::create_dir_all(&rt_dir).unwrap();

    let config_path = dir.path().join("config.toml");
    fs::write(&config_path, VALID_CONFIG).unwrap();
    let snaps_dir = dir.path().join("snapshots");
    fs::create_dir_all(&snaps_dir).unwrap();
    fs::write(snaps_dir.join("live.toml"), SNAPSHOT_ALT).unwrap();

    let mut child = voxid(&rt_dir)
        .arg("--config")
        .arg(&config_path)
        .args(["run", "--foreground"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("running"), "unexpected first line: {line:?}");

    // Wait briefly for engine.sock to be ready
    let sock = rt_dir.join("engine.sock");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !sock.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(sock.exists(), "engine.sock was not created");

    // Duplicate `voxid run` must fail with AlreadyRunning
    let dup = run_with_config(&rt_dir, &config_path, &["run", "--foreground"]);
    assert_failure(&dup);

    // `voxid status` over IPC
    let status = run_with_config(&rt_dir, &config_path, &["status"]);
    assert_success(&status);
    assert!(stdout(&status).contains("running: true"));

    // `voxid devices gain`
    let gain = run_with_config(
        &rt_dir,
        &config_path,
        &["devices", "gain", "--id", "mic-main", "--db", "-6.0"],
    );
    assert_success(&gain);
    let saved = fs::read_to_string(&config_path).unwrap();
    assert!(
        saved.contains("gain_db = -6.0"),
        "config not updated:\n{saved}"
    );

    // `voxid snapshot apply live`
    let snap = run_with_config(&rt_dir, &config_path, &["snapshot", "apply", "live"]);
    assert_success(&snap);
    let saved_after_snap = fs::read_to_string(&config_path).unwrap();
    assert!(
        saved_after_snap.contains("active_snapshot = \"live\""),
        "snapshot not persisted:\n{saved_after_snap}"
    );
    assert!(
        saved_after_snap.contains("gain_db = -3.0"),
        "snapshot gain not persisted:\n{saved_after_snap}"
    );

    // `voxid monitor set` and `voxid bus monitor`
    let mon = run_with_config(
        &rt_dir,
        &config_path,
        &["monitor", "set", "MacBook Pro Speakers"],
    );
    assert_success(&mon);
    let bus_mon = run_with_config(
        &rt_dir,
        &config_path,
        &["bus", "monitor", "--id", "obs", "on"],
    );
    assert_success(&bus_mon);

    // Clean shutdown
    let killed = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let exit = child.wait().unwrap();
    assert!(exit.success(), "daemon exited with {exit:?}");
}
