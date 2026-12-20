//! Integration tests for `voxid install` and `voxid uninstall` CLI commands (root ADR 0202).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn voxid_bin() -> &'static str {
    env!("CARGO_BIN_EXE_voxid")
}

fn unique_temp_dir(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "voxid-cli-adr0202-{name}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0202_a1_install_verify_and_uninstall_dry_run_cli() {
    let dir = unique_temp_dir("cli");
    let cfg_dir = dir.join("cfg");
    let hal_dir = dir.join("hal");
    let rt_dir = dir.join("rt");
    let log_dir = dir.join("logs");
    let home_dir = dir.join("home");
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::create_dir_all(&hal_dir).unwrap();
    fs::create_dir_all(&rt_dir).unwrap();
    fs::create_dir_all(&log_dir).unwrap();
    fs::create_dir_all(home_dir.join("Downloads")).unwrap();
    let cfg_path = cfg_dir.join("config.toml");
    fs::write(&cfg_path, b"version = 1\n").unwrap();

    // voxid install --help
    let help_install = Command::new(voxid_bin())
        .args(["install", "--help"])
        .output()
        .unwrap();
    assert!(help_install.status.success());
    let help_install_out = String::from_utf8_lossy(&help_install.stdout);
    assert!(help_install_out.contains("Inspect and verify Voxid installation"));
    assert!(help_install_out.contains("verify"));

    // voxid install verify --help
    let help_verify = Command::new(voxid_bin())
        .args(["install", "verify", "--help"])
        .output()
        .unwrap();
    assert!(help_verify.status.success());
    let help_verify_out = String::from_utf8_lossy(&help_verify.stdout);
    assert!(help_verify_out.contains("--format"));
    assert!(help_verify_out.contains("json"));

    // voxid uninstall --help
    let help_uninstall = Command::new(voxid_bin())
        .args(["uninstall", "--help"])
        .output()
        .unwrap();
    assert!(help_uninstall.status.success());
    let help_uninstall_out = String::from_utf8_lossy(&help_uninstall.stdout);
    for flag in [
        "--dry-run",
        "--yes",
        "--remove-user-data",
        "--stop-recording",
        "--verify-only",
    ] {
        assert!(help_uninstall_out.contains(flag), "missing {flag}");
    }

    // voxid install verify --format json (returns valid JSON health report).
    let verify = Command::new(voxid_bin())
        .args(["--config"])
        .arg(&cfg_path)
        .args(["install", "verify", "--format", "json"])
        .env("VOXID_HAL_DIR", &hal_dir)
        .env("VOXID_RUNTIME_DIR", &rt_dir)
        .env("VOXID_LOG_DIR", &log_dir)
        .env("HOME", &home_dir)
        .output()
        .unwrap();
    let verify_json: serde_json::Value = serde_json::from_slice(&verify.stdout)
        .expect("voxid install verify --format json must emit valid JSON");
    assert_eq!(
        verify_json["shm_protocol_version"],
        voxid::driver::SHM_PROTOCOL_VERSION
    );
    assert_eq!(
        verify_json["ipc_protocol_version"],
        voxid::engine::IPC_PROTOCOL_VERSION
    );
    assert!(
        verify_json["checks"]
            .as_array()
            .is_some_and(|a| a.len() == 4)
    );
    #[cfg(target_os = "macos")]
    {
        assert_eq!(verify_json["virtual_io_ready"], false);
        assert!(!verify.status.success());
    }

    // voxid uninstall --dry-run must exit 0 and preserve files.
    let dry_run = Command::new(voxid_bin())
        .args(["--config"])
        .arg(&cfg_path)
        .args(["uninstall", "--dry-run"])
        .env("VOXID_HAL_DIR", &hal_dir)
        .env("VOXID_RUNTIME_DIR", &rt_dir)
        .env("VOXID_LOG_DIR", &log_dir)
        .env("HOME", &home_dir)
        .output()
        .unwrap();
    assert!(dry_run.status.success());
    let dry_out = String::from_utf8_lossy(&dry_run.stdout);
    assert!(dry_out.contains("remove_user_data=false"));
    assert!(dry_out.contains("Protected paths"));
    assert!(cfg_path.exists());

    // voxid uninstall --verify-only detects existing runtime/log dirs as residuals.
    let verify_only = Command::new(voxid_bin())
        .args(["--config"])
        .arg(&cfg_path)
        .args(["uninstall", "--verify-only"])
        .env("VOXID_HAL_DIR", &hal_dir)
        .env("VOXID_RUNTIME_DIR", &rt_dir)
        .env("VOXID_LOG_DIR", &log_dir)
        .env("HOME", &home_dir)
        .output()
        .unwrap();
    let verify_only_out = String::from_utf8_lossy(&verify_only.stdout);
    assert!(verify_only_out.contains("Residual check:"));
    assert!(!verify_only.status.success());

    let _ = fs::remove_dir_all(&dir);
}
