use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use voxid::daemon::DaemonServiceKind;
use voxid::fs::resolve_default_config_path_for;

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx218c-{label}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0218_i1_i2_a2_daemon_install_and_start_never_create_missing_config() {
    let voxid_bin = env!("CARGO_BIN_EXE_voxid");
    let home = temp_dir("daemon-home");
    let xdg = home.join(".config");
    let appdata = home.join("AppData").join("Roaming");
    let missing_cfg = home
        .join("missing-parent")
        .join("voxid")
        .join("config.toml");

    let dry = Command::new(voxid_bin)
        .current_dir(&home)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .env("APPDATA", &appdata)
        .env_remove("VOXID_CONFIG")
        .args([
            "--config",
            missing_cfg.to_str().unwrap(),
            "daemon",
            "install",
            "--dry-run",
            "--no-start",
        ])
        .output()
        .expect("run daemon install --dry-run");
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let stdout = String::from_utf8_lossy(&dry.stdout);
    match DaemonServiceKind::current() {
        DaemonServiceKind::MacOsLaunchAgent => {
            assert!(stdout.contains("<key>PathState</key>"), "stdout:\n{stdout}");
            assert!(
                !stdout.contains("<key>RunAtLoad</key>"),
                "stdout:\n{stdout}"
            );
            assert!(
                !stdout.contains("<key>SuccessfulExit</key>"),
                "stdout:\n{stdout}"
            );
        }
        DaemonServiceKind::LinuxSystemdUser => {
            assert!(stdout.contains("ConditionPathExists="), "stdout:\n{stdout}");
        }
        DaemonServiceKind::WindowsUserTask => {
            assert!(stdout.contains("<Count>3</Count>"), "stdout:\n{stdout}");
        }
    }
    assert!(!missing_cfg.exists());

    // Actual install into isolated HOME must not create missing config.toml.
    let install = Command::new(voxid_bin)
        .current_dir(&home)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .env("APPDATA", &appdata)
        .env_remove("VOXID_CONFIG")
        .args([
            "--config",
            missing_cfg.to_str().unwrap(),
            "daemon",
            "install",
            "--no-start",
        ])
        .output()
        .expect("run daemon install");
    assert!(
        install.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&install.stderr)
    );
    assert!(
        !missing_cfg.exists() && !missing_cfg.parent().unwrap().exists(),
        "daemon install must never create missing config.toml"
    );

    // `daemon start` against missing config must fail non-zero and not create config.toml.
    let start = Command::new(voxid_bin)
        .current_dir(&home)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .env("APPDATA", &appdata)
        .env_remove("VOXID_CONFIG")
        .args(["--config", missing_cfg.to_str().unwrap(), "daemon", "start"])
        .output()
        .expect("run daemon start");
    assert!(
        !start.status.success(),
        "daemon start must fail when config is missing"
    );
    let stderr = String::from_utf8_lossy(&start.stderr);
    assert!(
        stderr.contains("does not exist"),
        "expected missing config error, got: {stderr}"
    );
    assert!(
        !missing_cfg.exists() && !missing_cfg.parent().unwrap().exists(),
        "daemon start must never create missing config.toml"
    );

    let _ = fs::remove_dir_all(&home);
}

#[test]
fn adr0218_i1_i2_a2_voxid_run_rejects_missing_default_and_explicit_config() {
    let voxid_bin = env!("CARGO_BIN_EXE_voxid");
    let home = temp_dir("run-missing");
    let xdg = home.join(".config");
    let appdata = home.join("AppData").join("Roaming");
    let os_default = resolve_default_config_path_for(
        voxid::driver::Platform::current(),
        None,
        None,
        false,
        Some(xdg.to_str().unwrap()),
        Some(home.to_str().unwrap()),
        Some(appdata.to_str().unwrap()),
    );
    let explicit_missing = home.join("explicit").join("missing.toml");

    for args in [
        vec!["run", "--foreground"],
        vec![
            "--config",
            os_default.to_str().unwrap(),
            "run",
            "--foreground",
        ],
        vec![
            "--config",
            explicit_missing.to_str().unwrap(),
            "run",
            "--foreground",
        ],
    ] {
        let out = Command::new(voxid_bin)
            .current_dir(&home)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &xdg)
            .env("APPDATA", &appdata)
            .env_remove("VOXID_CONFIG")
            .args(&args)
            .output()
            .expect("run voxid run");
        assert!(!out.status.success(), "expected failure for args {args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("does not exist"),
            "args {args:?}: expected 'does not exist', got: {stderr}"
        );
        assert!(!os_default.exists(), "default config must not be created");
        assert!(
            !explicit_missing.exists(),
            "explicit missing config must not be created"
        );
    }

    // Invalid TOML must not be overwritten or repaired.
    let bad_cfg = home.join("invalid.toml");
    let bad_content = "not = [valid toml\n";
    fs::write(&bad_cfg, bad_content).unwrap();
    let bad_out = Command::new(voxid_bin)
        .current_dir(&home)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &xdg)
        .env("APPDATA", &appdata)
        .env_remove("VOXID_CONFIG")
        .args(["--config", bad_cfg.to_str().unwrap(), "run", "--foreground"])
        .output()
        .expect("run voxid with invalid TOML");
    assert!(!bad_out.status.success(), "invalid TOML must fail");
    assert_eq!(
        fs::read_to_string(&bad_cfg).unwrap(),
        bad_content,
        "invalid TOML must not be overwritten"
    );

    let _ = fs::remove_dir_all(&home);
}
