//! Integration tests of the `voxid` binary for ADR 0001
//! (docs/adr/0001-crate-layout-cli-and-plaintext-config.md).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{isolated_voxid, shared_root};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path =
            std::env::temp_dir().join(format!("voxid-cli-test-{label}-{}-{n}", std::process::id()));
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

fn voxid() -> Command {
    static RT_COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = RT_COUNTER.fetch_add(1, Ordering::SeqCst);
    let mut command = isolated_voxid(&shared_root());
    command.env(
        "VOXID_RUNTIME_DIR",
        std::env::temp_dir().join(format!("voxid-cli-rt-{}-{n}", std::process::id())),
    );
    command
}

fn run_with_config(config: &Path, args: &[&str]) -> Output {
    voxid()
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
        "expected failure\nstdout:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

const VALID_CONFIG: &str = r#"schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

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

#[test]
fn adr0001_a3_cli_help_outputs() {
    let root = voxid().arg("--help").output().unwrap();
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
  player          Run and inspect the player of the audio files
  engine          Low-level audio engine runtime commands
  service         Manage the systemd user unit for `voxid run` (Linux)
  perf            Inspect embedded profiler metrics, hotspots, and run offline benchmarks
  record          Manage audio recording and output directory
  ducking         Manage sidechain ducking rules
  bgm             Control the BGM deck playback and fade transitions
  foley           Manage foley loop tracks played through the Foley Loops input
  se              Trigger and inspect independent FIFO SE queues
  obs             Manage OBS WebSocket v5 scene-triggered preset switching
  help            Show human-readable or AI-structured help for voxid commands

Options:
  -c, --config <PATH>  Path to config.toml [env: VOXID_CONFIG=]
  -h, --help           Print help
  -V, --version        Print version
"
    );

    let devices = voxid().args(["devices", "--help"]).output().unwrap();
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

Options:
  -h, --help  Print help
"
    );

    let snapshot = voxid().args(["snapshot", "--help"]).output().unwrap();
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
fn adr0001_a4_cli_device_and_snapshot_lifecycle() {
    let dir = TempDir::new("a4");
    let config = dir.path().join("config.toml");

    // `add` creates config.toml when it does not exist yet.
    assert_success(&run_with_config(
        &config,
        &[
            "devices", "add", "--kind", "input", "--id", "mic-main", "--name", "Main Mic",
        ],
    ));
    assert_success(&run_with_config(
        &config,
        &[
            "devices", "add", "--kind", "output", "--id", "obs", "--name", "OBS",
        ],
    ));
    assert_success(&run_with_config(
        &config,
        &[
            "devices", "add", "--kind", "input", "--id", "aux", "--name", "Aux",
        ],
    ));
    let after_add = fs::read_to_string(&config).unwrap();
    assert!(after_add.starts_with("schema_version = 1\n"), "{after_add}");
    // Inputs are sorted by id regardless of insertion order.
    let aux = after_add.find("id = \"aux\"").unwrap();
    let mic = after_add.find("id = \"mic-main\"").unwrap();
    assert!(aux < mic, "{after_add}");

    // Duplicate ids are rejected without touching the file.
    assert_failure(&run_with_config(
        &config,
        &[
            "devices", "add", "--kind", "input", "--id", "aux", "--name", "Again",
        ],
    ));
    assert_eq!(fs::read_to_string(&config).unwrap(), after_add);

    let list = run_with_config(&config, &["devices", "list"]);
    assert_success(&list);
    let listed = stdout(&list);
    assert!(listed.contains("mic-main"), "{listed}");
    assert!(listed.contains("Main Mic"), "{listed}");
    assert!(listed.contains("obs"), "{listed}");
    let inputs_only = stdout(&run_with_config(
        &config,
        &["devices", "list", "--kind", "input"],
    ));
    assert!(inputs_only.contains("mic-main"), "{inputs_only}");
    assert!(!inputs_only.contains("obs"), "{inputs_only}");

    assert_success(&run_with_config(
        &config,
        &["devices", "disable", "--id", "mic-main"],
    ));
    let disabled = fs::read_to_string(&config).unwrap();
    let mic_block = &disabled[disabled.find("id = \"mic-main\"").unwrap()..];
    assert!(mic_block.contains("enabled = false"), "{disabled}");
    assert!(stdout(&run_with_config(&config, &["devices", "list"])).contains("disabled"));

    assert_success(&run_with_config(
        &config,
        &["devices", "enable", "--id", "mic-main"],
    ));
    assert_eq!(fs::read_to_string(&config).unwrap(), after_add);

    assert_success(&run_with_config(
        &config,
        &["devices", "gain", "--id", "mic-main", "--db", "-6.0"],
    ));
    let gained = fs::read_to_string(&config).unwrap();
    assert!(gained.contains("gain_db = -6.0"), "{gained}");

    let status = run_with_config(&config, &["status"]);
    assert_success(&status);
    let status_text = stdout(&status);
    assert!(status_text.contains("schema_version: 1"), "{status_text}");
    assert!(status_text.contains("mic-main"), "{status_text}");

    assert_success(&run_with_config(
        &config,
        &["devices", "remove", "--id", "aux"],
    ));
    let removed = fs::read_to_string(&config).unwrap();
    assert!(!removed.contains("\"aux\""), "{removed}");

    // Snapshot apply replaces the mixer state and records the active snapshot.
    let snapshots = dir.path().join("snapshots");
    fs::create_dir_all(&snapshots).unwrap();
    fs::write(
        snapshots.join("stream-default.toml"),
        r#"schema_version = 1
id = "stream-default"
name = "Stream default"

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
level_db = -1.5
tap = "pre_fader"
enabled = true
"#,
    )
    .unwrap();
    assert_success(&run_with_config(
        &config,
        &["snapshot", "apply", "stream-default"],
    ));
    let applied = fs::read_to_string(&config).unwrap();
    assert!(
        applied.contains("active_snapshot = \"stream-default\""),
        "{applied}"
    );
    assert!(applied.contains("gain_db = -3.0"), "{applied}");
    assert!(applied.contains("tap = \"pre_fader\""), "{applied}");

    // Re-running the same operation yields byte-identical output.
    assert_success(&run_with_config(
        &config,
        &["snapshot", "apply", "stream-default"],
    ));
    assert_eq!(fs::read_to_string(&config).unwrap(), applied);

    // `VOXID_CONFIG` selects the config file when `--config` is absent.
    let via_env = voxid()
        .env("VOXID_CONFIG", &config)
        .args(["devices", "list"])
        .output()
        .unwrap();
    assert_success(&via_env);
    assert!(stdout(&via_env).contains("mic-main"));

    // No temporary files are left next to config.toml. The lock file stays (root ADR 0247), and so
    // does what moving the audio files to the player writes (root ADR 0262).
    let leftovers: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| {
            ![
                "config.toml",
                ".config.toml.lock",
                "snapshots",
                "player.toml",
                "config.toml.pre-adr0262.bak",
            ]
            .contains(&name.as_str())
        })
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn adr0001_i6_unknown_target_preserves_config_file() {
    let dir = TempDir::new("i6");
    let config = dir.path().join("config.toml");
    fs::write(&config, VALID_CONFIG).unwrap();

    let cases: [&[&str]; 5] = [
        &["devices", "enable", "--id", "ghost"],
        &["devices", "disable", "--id", "ghost"],
        &["devices", "remove", "--id", "ghost"],
        &["devices", "gain", "--id", "ghost", "--db", "1.0"],
        &["snapshot", "apply", "ghost"],
    ];
    for args in cases {
        let output = run_with_config(&config, args);
        assert_failure(&output);
        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            VALID_CONFIG,
            "{args:?} modified config.toml"
        );
    }

    // Unknown targets against a missing config file do not create it.
    let missing = dir.path().join("missing.toml");
    assert_failure(&run_with_config(
        &missing,
        &["devices", "enable", "--id", "ghost"],
    ));
    assert!(!missing.exists());
}

#[test]
fn adr0001_a5_cli_run_validates_config() {
    let dir = TempDir::new("a5");
    let invalid = dir.path().join("invalid.toml");
    fs::write(
        &invalid,
        VALID_CONFIG.replace("output_id = \"obs\"", "output_id = \"ghost\""),
    )
    .unwrap();
    let output = run_with_config(&invalid, &["run"]);
    assert_failure(&output);
    assert!(!stdout(&output).contains("running"));

    let wrong_schema = dir.path().join("schema.toml");
    fs::write(
        &wrong_schema,
        VALID_CONFIG.replace("schema_version = 1", "schema_version = 2"),
    )
    .unwrap();
    assert_failure(&run_with_config(&wrong_schema, &["run"]));

    #[cfg(unix)]
    {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;

        let valid = dir.path().join("config.toml");
        fs::write(&valid, VALID_CONFIG).unwrap();
        let mut child = voxid()
            .arg("--config")
            .arg(&valid)
            .arg("run")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.contains("running"), "unexpected first line: {line:?}");

        let killed = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(killed.success());
        let status = child.wait().unwrap();
        assert!(status.success(), "run exited with {status:?}");
        assert_eq!(fs::read_to_string(&valid).unwrap(), VALID_CONFIG);
    }
}
