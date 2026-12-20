#![cfg(all(unix, not(target_arch = "wasm32")))]
//! CLI and live-engine IPC integration tests for ADR 0010
//! (docs/adr/0010-cli-mixer-group-send-commands.md).

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use voxid::config::{InputSoloMode, VoxidConfig};
use voxid::engine::{IpcRequest, IpcResponse, IpcServer, socket_file_path};

const BIN: &str = env!("CARGO_BIN_EXE_voxid");

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "voxid-adr0010-cli-{label}-{}-{n}",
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
    let mut command = Command::new(BIN);
    command.env_remove("VOXID_CONFIG");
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

const INITIAL_CONFIG: &str = r#"schema_version = 1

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
id = "bus-stream"
name = "Stream Bus"
enabled = true
gain_db = 0.0
mute = false
"#;

#[test]
fn adr0010_a1_cli_help_outputs_match_spec() {
    let dir = TempDir::new("a1");
    let rt = dir.path().join("rt");

    let root = voxid(&rt).arg("--help").output().unwrap();
    assert_success(&root);
    assert_eq!(
        stdout(&root),
        "\
Virtual audio device and mixer CLI for voxid

Usage: voxid [OPTIONS] [COMMAND]

Commands:
  status          Show current configuration and device status
  devices         Manage input and output devices
  group           Manage channel groups
  send            Manage sends from inputs to output buses
  bus             Manage output bus routing and monitoring
  snapshot        Manage and apply mixer snapshots
  profile         Manage voice conversion profiles (profiles/<id>.toml)
  config-profile  Manage reusable audio configuration profiles (config-profiles/<id>.toml)
  chain           Export and import hardware-independent portable DSP chain presets (*.voxid-chain.toml)
  monitor         Manage physical monitor output device
  run             Run the headless audio routing daemon
  driver          Install, update, and remove the native virtual audio driver
  install         Inspect and verify Voxid installation and virtual audio I/O readiness
  uninstall       Uninstall Voxid, its virtual audio driver, and user-level daemon registration
  daemon          Manage the unprivileged user-level voxid audio daemon service
  engine          Low-level audio engine runtime commands
  service         Manage the systemd user unit for `voxid run` (Linux)
  perf            Inspect embedded profiler metrics, hotspots, and run offline benchmarks
  record          Manage audio recording and output directory
  ducking         Manage sidechain ducking rules
  bgm             Control the BGM deck playback and fade transitions
  se              Trigger and inspect independent FIFO SE queues
  obs             Manage OBS WebSocket v5 scene-triggered preset switching
  help            Show human-readable or AI-structured help for voxid commands

Options:
  -c, --config <PATH>  Path to config.toml [env: VOXID_CONFIG=]
  -h, --help           Print help
  -V, --version        Print version
"
    );

    let devices = voxid(&rt).args(["devices", "--help"]).output().unwrap();
    assert_success(&devices);
    assert_eq!(
        stdout(&devices),
        "\
Manage input and output devices

Usage: voxid devices <COMMAND>

Commands:
  list      List configured input and output devices
  discover  Discover OS physical audio devices and virtual backend status
  add       Add an input or output device
  remove    Remove a configured device
  rename    Rename a configured device
  enable    Enable a configured device
  disable   Disable a configured device
  gain      Set device volume gain in dB
  pan       Set input stereo pan (-1.0 to 1.0)
  mute      Mute a configured device
  unmute    Unmute a configured device
  solo      Set input solo monitor mode
  phase     Toggle input phase inversion
  delay     Set input delay compensation in milliseconds
  bypass    Toggle input voice conversion bypass
  trigger   Trigger playback from the beginning of a file audio source
  stop      Stop playback of a file audio source
  play      Start or stop a loop audio source

Options:
  -h, --help  Print help
"
    );

    let group = voxid(&rt).args(["group", "--help"]).output().unwrap();
    assert_success(&group);
    assert_eq!(
        stdout(&group),
        "\
Manage channel groups

Usage: voxid group <COMMAND>

Commands:
  list           List configured channel groups
  create         Create a new channel group
  delete         Delete a channel group
  add-member     Add a device member to a channel group
  remove-member  Remove a device member from a channel group
  enable         Enable a channel group
  disable        Disable a channel group
  gain           Set channel group master gain in dB
  solo           Toggle channel group solo

Options:
  -h, --help  Print help
"
    );

    let send = voxid(&rt).args(["send", "--help"]).output().unwrap();
    assert_success(&send);
    assert_eq!(
        stdout(&send),
        "\
Manage sends from inputs to output buses

Usage: voxid send <COMMAND>

Commands:
  list    List configured mixer sends
  set     Create or update a send from an input to an output bus
  remove  Remove a send between an input and an output bus

Options:
  -h, --help  Print help
"
    );

    let bus = voxid(&rt).args(["bus", "--help"]).output().unwrap();
    assert_success(&bus);
    assert_eq!(
        stdout(&bus),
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

    let snapshot = voxid(&rt).args(["snapshot", "--help"]).output().unwrap();
    assert_success(&snapshot);
    assert_eq!(
        stdout(&snapshot),
        "\
Manage and apply mixer snapshots

Usage: voxid snapshot <COMMAND>

Commands:
  list   List saved mixer snapshots
  save   Save current mixer state as a snapshot
  apply  Apply a saved snapshot to the current configuration

Options:
  -h, --help  Print help
"
    );
}

#[test]
fn adr0010_i6_snapshot_save_list_apply_roundtrip_and_path_guard() {
    let dir = TempDir::new("i6");
    let rt = dir.path().join("rt");
    let config = dir.path().join("config.toml");
    fs::write(&config, INITIAL_CONFIG).unwrap();

    // Path traversal / invalid IDs rejected
    for bad in ["../evil", ".hidden", "a/b"] {
        assert_failure(&run_with_config(&rt, &config, &["snapshot", "save", bad]));
    }

    // Mutate state, save snapshot, mutate again, apply snapshot, verify roundtrip
    assert_success(&run_with_config(
        &rt,
        &config,
        &["devices", "pan", "--id", "mic-main", "--value", "-0.5"],
    ));
    assert_success(&run_with_config(
        &rt,
        &config,
        &[
            "group", "create", "--id", "dca-1", "--name", "Voice", "--kind", "dca",
        ],
    ));
    assert_success(&run_with_config(
        &rt,
        &config,
        &[
            "group",
            "add-member",
            "--id",
            "dca-1",
            "--member",
            "mic-main",
        ],
    ));
    assert_success(&run_with_config(
        &rt,
        &config,
        &[
            "send",
            "set",
            "--input",
            "mic-main",
            "--output",
            "bus-stream",
            "--db",
            "-3.0",
            "--tap",
            "pre",
        ],
    ));
    assert_success(&run_with_config(
        &rt,
        &config,
        &["snapshot", "save", "valid-1", "--name", "Valid One"],
    ));

    let list_out = run_with_config(&rt, &config, &["snapshot", "list"]);
    assert_success(&list_out);
    let list_text = stdout(&list_out);
    assert!(list_text.contains("valid-1"), "{list_text}");
    assert!(list_text.contains("Valid One"), "{list_text}");

    let saved_cfg = VoxidConfig::from_toml_str(&fs::read_to_string(&config).unwrap()).unwrap();

    // Mutate away from saved state
    assert_success(&run_with_config(
        &rt,
        &config,
        &["devices", "pan", "--id", "mic-main", "--value", "0.75"],
    ));
    assert_success(&run_with_config(
        &rt,
        &config,
        &[
            "send",
            "remove",
            "--input",
            "mic-main",
            "--output",
            "bus-stream",
        ],
    ));

    // Apply snapshot and compare logical state
    assert_success(&run_with_config(
        &rt,
        &config,
        &["snapshot", "apply", "valid-1"],
    ));
    let restored_cfg = VoxidConfig::from_toml_str(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(restored_cfg.inputs, saved_cfg.inputs);
    assert_eq!(restored_cfg.outputs, saved_cfg.outputs);
    assert_eq!(restored_cfg.groups, saved_cfg.groups);
    assert_eq!(restored_cfg.sends, saved_cfg.sends);
    assert_eq!(restored_cfg.active_snapshot.as_deref(), Some("valid-1"));
}

#[cfg(unix)]
#[test]
fn adr0010_i7_a5_ipc_error_rolls_back_config_file() {
    let dir = TempDir::new("i7");
    let rt = dir.path().join("rt");
    fs::create_dir_all(&rt).unwrap();
    let sock_path = socket_file_path(&rt);
    let config = dir.path().join("config.toml");
    fs::write(&config, INITIAL_CONFIG).unwrap();
    let original_bytes = fs::read(&config).unwrap();

    let server = IpcServer::bind(&sock_path).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let seen = Arc::new(Mutex::new(Vec::<IpcRequest>::new()));
    let seen_srv = Arc::clone(&seen);

    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::SeqCst) {
            let _ = server.poll(|req| {
                seen_srv.lock().unwrap().push(req);
                IpcResponse::Error {
                    code: "rejected".to_string(),
                    message: "simulated engine rejection".to_string(),
                }
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let cases: [&[&str]; 6] = [
        &["bus", "gain", "--id", "bus-stream", "--db", "-3.0"],
        &["devices", "pan", "--id", "mic-main", "--value", "0.5"],
        &["devices", "solo", "--id", "mic-main", "pfl"],
        &["group", "create", "--id", "g1"],
        &[
            "send",
            "set",
            "--input",
            "mic-main",
            "--output",
            "bus-stream",
            "--db",
            "0.0",
        ],
        &["bus", "mute", "--id", "bus-stream"],
    ];

    for args in cases {
        let out = run_with_config(&rt, &config, args);
        assert_failure(&out);
        assert_eq!(
            fs::read(&config).unwrap(),
            original_bytes,
            "config.toml was not rolled back after IPC error for {args:?}"
        );
    }

    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap();
    assert!(!seen.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn adr0010_a2_a3_a4_cli_full_mixer_lifecycle_with_live_engine() {
    let dir = TempDir::new("a2-a4");
    let rt = dir.path().join("rt");
    let config = dir.path().join("config.toml");
    fs::write(&config, INITIAL_CONFIG).unwrap();

    let mut daemon = voxid(&rt)
        .arg("--config")
        .arg(&config)
        .arg("run")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let mut reader = BufReader::new(daemon.stdout.take().unwrap());
    let mut first_line = String::new();
    reader.read_line(&mut first_line).unwrap();
    assert!(
        first_line.contains("running"),
        "unexpected line: {first_line:?}"
    );

    let sock = socket_file_path(&rt);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !sock.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(sock.exists(), "engine.sock was not created");

    let cmds: &[&[&str]] = &[
        &["devices", "pan", "--id", "mic-main", "--value", "-0.25"],
        &["devices", "mute", "--id", "mic-main"],
        &["devices", "unmute", "--id", "mic-main"],
        &["devices", "solo", "--id", "mic-main", "pfl"],
        &["devices", "phase", "--id", "mic-main", "on"],
        &["devices", "delay", "--id", "mic-main", "--ms", "12.5"],
        &["devices", "bypass", "--id", "mic-main", "on"],
        &[
            "group",
            "create",
            "--id",
            "dca-voice",
            "--name",
            "Voice DCA",
            "--kind",
            "dca",
        ],
        &[
            "group",
            "add-member",
            "--id",
            "dca-voice",
            "--member",
            "mic-main",
        ],
        &["group", "disable", "--id", "dca-voice"],
        &["group", "enable", "--id", "dca-voice"],
        &["group", "gain", "--id", "dca-voice", "--db", "-3.0"],
        &["group", "solo", "--id", "dca-voice", "on"],
        &[
            "send",
            "set",
            "--input",
            "mic-main",
            "--output",
            "bus-stream",
            "--db",
            "-1.5",
            "--tap",
            "post",
        ],
        &["send", "list"],
        &["bus", "gain", "--id", "bus-stream", "--db", "-2.0"],
        &["bus", "mute", "--id", "bus-stream"],
        &["bus", "unmute", "--id", "bus-stream"],
        &["bus", "monitor", "--id", "bus-stream", "on"],
        &["snapshot", "save", "live-snap", "--name", "Live Snap"],
        &["snapshot", "list"],
        &["snapshot", "apply", "live-snap"],
        &["group", "list"],
        &[
            "group",
            "remove-member",
            "--id",
            "dca-voice",
            "--member",
            "mic-main",
        ],
        &["group", "delete", "--id", "dca-voice"],
        &[
            "send",
            "remove",
            "--input",
            "mic-main",
            "--output",
            "bus-stream",
        ],
    ];

    for args in cmds {
        assert_success(&run_with_config(&rt, &config, args));
    }

    // Verify final disk state
    let final_cfg = VoxidConfig::from_toml_str(&fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(final_cfg.inputs[0].pan, -0.25);
    assert_eq!(final_cfg.inputs[0].solo, InputSoloMode::Pfl);
    assert!(final_cfg.inputs[0].phase_invert);
    assert_eq!(final_cfg.inputs[0].delay_ms, 12.5);
    assert!(final_cfg.inputs[0].bypass);
    assert_eq!(final_cfg.outputs[0].gain_db, -2.0);
    assert!(!final_cfg.outputs[0].mute);
    assert!(final_cfg.outputs[0].monitor);
    assert!(final_cfg.groups.is_empty());
    assert!(final_cfg.sends.is_empty());

    // Stop daemon cleanly
    let killed = Command::new("kill")
        .args(["-TERM", &daemon.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let status = daemon.wait().unwrap();
    assert!(status.success(), "daemon exited with {status:?}");
}
