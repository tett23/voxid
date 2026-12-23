//! Integration tests of `voxid driver` and `voxid service` for ADR 0008
//! (docs/adr/0008-native-driver-install-and-permissions.md) and root ADR 0248
//! (docs/adr/0248-skip-reinstalling-identical-hal-driver.md).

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
        let path = std::env::temp_dir().join(format!(
            "voxid-driver-cli-test-{label}-{}-{n}",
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

fn voxid() -> Command {
    isolated_voxid(&shared_root())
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

fn create_test_bundle(dir: &Path, version: &str, protocol_version: u32) -> PathBuf {
    let bundle = dir.join("Voxid.driver");
    let contents = bundle.join("Contents");
    let macos = contents.join("MacOS");
    fs::create_dir_all(&macos).unwrap();
    fs::write(macos.join("Voxid"), b"stub").unwrap();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.github.tett23.voxid.driver</string>
    <key>CFBundleExecutable</key>
    <string>Voxid</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>VoxidShmProtocolVersion</key>
    <integer>{protocol_version}</integer>
</dict>
</plist>
"#
    );
    fs::write(contents.join("Info.plist"), plist).unwrap();
    bundle
}

#[test]
fn adr0008_a1_driver_and_service_help_outputs() {
    let driver = voxid().args(["driver", "--help"]).output().unwrap();
    assert_success(&driver);
    assert_eq!(
        stdout(&driver),
        "\
Install, update, and remove the native virtual audio driver

On macOS, install and uninstall change /Library/Audio/Plug-Ins/HAL and
restart coreaudiod. They require administrator rights. voxid never runs
sudo itself: run these commands with sudo yourself.
On Linux, no system driver is needed; virtual devices are PipeWire nodes
owned by `voxid run`.

Usage: voxid driver <COMMAND>

Commands:
  status     Show driver, protocol, and microphone permission status
  install    Install or update the HAL driver bundle (macOS, requires sudo)
  uninstall  Remove the HAL driver bundle (macOS, requires sudo)

Options:
  -h, --help  Print help
"
    );

    let uninstall = voxid()
        .args(["driver", "uninstall", "--help"])
        .output()
        .unwrap();
    assert_success(&uninstall);
    assert_eq!(
        stdout(&uninstall),
        "\
Remove the HAL driver bundle (macOS, requires sudo)

Removes /Library/Audio/Plug-Ins/HAL/Voxid.driver and restarts coreaudiod.
Does nothing and exits 0 if the driver is not installed.

Usage: voxid driver uninstall [OPTIONS]

Options:
      --dry-run     Print the steps without changing anything
      --no-restart  Do not restart coreaudiod (restart or reboot later)
  -h, --help        Print help
"
    );

    let status = voxid()
        .args(["driver", "status", "--help"])
        .output()
        .unwrap();
    assert_success(&status);
    assert_eq!(
        stdout(&status),
        "\
Show driver, protocol, and microphone permission status

Reads state only. Never changes files and never shows the microphone
permission prompt.

Usage: voxid driver status [OPTIONS]

Options:
      --format <FORMAT>  Output format [default: text] [possible values: text, json]
  -h, --help             Print help
"
    );

    let service = voxid().args(["service", "--help"]).output().unwrap();
    assert_success(&service);
    assert_eq!(
        stdout(&service),
        "\
Manage the systemd user unit for `voxid run` (Linux)

Writes or removes $XDG_CONFIG_HOME/systemd/user/voxid.service and runs
`systemctl --user daemon-reload`. Enabling and starting the unit is left
to you: run `systemctl --user enable --now voxid.service`.
Does not require root and refuses to run as root.

Usage: voxid service <COMMAND>

Commands:
  status     Show whether the user unit file exists and is up to date
  install    Write the user unit file
  uninstall  Remove the user unit file

Options:
  -h, --help  Print help
"
    );
}

#[test]
fn adr0248_a2_driver_install_help_output() {
    let install = voxid()
        .args(["driver", "install", "--help"])
        .output()
        .unwrap();
    assert_success(&install);
    assert_eq!(
        stdout(&install),
        "\
Install or update the HAL driver bundle (macOS, requires sudo)

Copies the bundle to /Library/Audio/Plug-Ins/HAL/Voxid.driver, sets
root:wheel ownership, and restarts coreaudiod. Audio in all apps stops
briefly while coreaudiod restarts.
If the same driver is already installed and loaded, changes nothing and
does not restart coreaudiod.

Usage: voxid driver install [OPTIONS] --bundle <PATH>

Options:
      --bundle <PATH>  Path to the built Voxid.driver bundle
      --force          Reinstall and restart coreaudiod even if the driver is unchanged
      --dry-run        Print the steps without changing anything
      --no-restart     Do not restart coreaudiod (restart or reboot later)
  -h, --help           Print help

Exit status:
  0   installed, updated, or already up to date (or nothing to do on Linux)
  65  the bundle is not a valid Voxid driver bundle
  66  the bundle path does not exist
  69  not supported on this platform
  74  a file operation failed; the previous driver was restored
  76  the bundle's shared-memory protocol version differs from this voxid
  77  administrator rights are required; nothing was changed
"
    );
}

#[test]
fn adr0248_i2_force_dry_run_prints_the_replacement_steps() {
    let dir = TempDir::new("force-dry-run");
    let build_dir = dir.path().join("build");
    let hal_dir = dir.path().join("hal");
    let bundle = create_test_bundle(&build_dir, "0.1.0", voxid::driver::SHM_PROTOCOL_VERSION);
    let installed = create_test_bundle(&hal_dir, "0.1.0", voxid::driver::SHM_PROTOCOL_VERSION);

    let out = voxid()
        .env("VOXID_HAL_DIR", &hal_dir)
        .args(["driver", "install", "--force", "--dry-run", "--bundle"])
        .arg(&bundle)
        .output()
        .unwrap();
    assert_success(&out);
    let staging = hal_dir.join(".Voxid.driver.staging");
    let previous = hal_dir.join(".Voxid.driver.previous");
    assert_eq!(
        stdout(&out),
        format!(
            "ensure directory {} (mode 755)\n\
             copy {} -> {staging}\n\
             set root:wheel ownership and modes on {staging}\n\
             rename {installed} -> {previous}\n\
             rename {staging} -> {installed}\n\
             remove {previous}\n\
             killall coreaudiod\n",
            hal_dir.display(),
            bundle.display(),
            staging = staging.display(),
            installed = installed.display(),
            previous = previous.display(),
        )
    );
    assert_eq!(fs::read_dir(&hal_dir).unwrap().count(), 1);
}

#[test]
fn adr0008_i5_dry_run_prints_plan_without_side_effects() {
    let dir = TempDir::new("dry-run");
    let build_dir = dir.path().join("build");
    let hal_dir = dir.path().join("hal");
    fs::create_dir_all(&build_dir).unwrap();
    fs::create_dir_all(&hal_dir).unwrap();
    let bundle = create_test_bundle(&build_dir, "0.1.0", voxid::driver::SHM_PROTOCOL_VERSION);

    let out = voxid()
        .env("VOXID_HAL_DIR", &hal_dir)
        .args([
            "driver",
            "install",
            "--bundle",
            bundle.to_str().unwrap(),
            "--dry-run",
        ])
        .output()
        .unwrap();
    assert_success(&out);
    let text = stdout(&out);
    assert!(text.contains("copy"), "dry-run output: {text}");
    assert!(
        text.contains("killall coreaudiod"),
        "dry-run output: {text}"
    );
    assert_eq!(fs::read_dir(&hal_dir).unwrap().count(), 0);
}

#[test]
fn adr0008_i8_status_is_read_only_and_never_prompts() {
    let dir = TempDir::new("status");
    let hal_dir = dir.path().join("hal");
    fs::create_dir_all(&hal_dir).unwrap();

    let out = voxid()
        .env("VOXID_HAL_DIR", &hal_dir)
        .args(["driver", "status"])
        .output()
        .unwrap();
    assert_success(&out);
    let text = stdout(&out);
    let expected_text = format!(
        "engine_protocol_version: {}",
        voxid::driver::SHM_PROTOCOL_VERSION
    );
    assert!(text.contains(&expected_text), "status: {text}");

    let json_out = voxid()
        .env("VOXID_HAL_DIR", &hal_dir)
        .args(["driver", "status", "--format", "json"])
        .output()
        .unwrap();
    assert_success(&json_out);
    let json = stdout(&json_out);
    let expected_json = format!(
        "\"engine_protocol_version\": {}",
        voxid::driver::SHM_PROTOCOL_VERSION
    );
    assert!(json.contains(&expected_json), "json: {json}");
    assert_eq!(fs::read_dir(&hal_dir).unwrap().count(), 0);
}

#[test]
fn adr0008_i11_service_install_writes_only_user_unit() {
    let dir = TempDir::new("service");
    let xdg = dir.path().join("xdg");
    let bin_dir = dir.path().join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_systemctl = bin_dir.join("systemctl");
    fs::write(&fake_systemctl, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake_systemctl, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let path_env = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let config_path = dir.path().join("config.toml");

    let out = voxid()
        .env("XDG_CONFIG_HOME", &xdg)
        .env("HOME", dir.path())
        .env("PATH", &path_env)
        .arg("--config")
        .arg(&config_path)
        .args(["service", "install"])
        .output()
        .unwrap();
    assert_success(&out);

    let unit_dir = xdg.join("systemd").join("user");
    let entries: Vec<_> = fs::read_dir(&unit_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["voxid.service"]);
    let unit_body = fs::read_to_string(unit_dir.join("voxid.service")).unwrap();
    assert!(unit_body.contains("ExecStart="));
    assert!(unit_body.contains("--config"));

    let out_un = voxid()
        .env("XDG_CONFIG_HOME", &xdg)
        .env("HOME", dir.path())
        .env("PATH", &path_env)
        .args(["service", "uninstall"])
        .output()
        .unwrap();
    assert_success(&out_un);
    assert!(!unit_dir.join("voxid.service").exists());
}

#[test]
fn adr0008_a7_no_sudo_in_tests_or_ci() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();

    // Check .github/workflows/
    let workflows_dir = repo_root.join(".github").join("workflows");
    if workflows_dir.is_dir() {
        for entry in fs::read_dir(&workflows_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                let content = fs::read_to_string(&path).unwrap();
                for (idx, line) in content.lines().enumerate() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("sudo apt-get ") {
                        continue;
                    }
                    assert!(
                        !trimmed.starts_with("sudo ") && !trimmed.contains(" sudo "),
                        "unexpected sudo in {}:{}: {trimmed}",
                        path.display(),
                        idx + 1
                    );
                }
            }
        }
    }

    // Check crates/ for sudo Command invocations
    fn scan_rs(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan_rs(&path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let content = fs::read_to_string(&path).unwrap();
                let needle = ["Command::new(", "\"", "sudo", "\")"].concat();
                assert!(
                    !content.contains(&needle),
                    "unexpected {needle} in {}",
                    path.display()
                );
            }
        }
    }
    scan_rs(&repo_root.join("crates"));
}
