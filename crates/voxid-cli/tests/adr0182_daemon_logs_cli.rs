#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use voxid::daemon::{
    render_linux_systemd_daemon_unit, render_linux_systemd_daemon_unit_with_log_dir,
    render_macos_launch_agent_plist, render_macos_launch_agent_plist_with_log_dir,
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(label: &str) -> PathBuf {
    let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0182-cli-{label}-{}-{seq}-{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn voxid_bin() -> &'static str {
    env!("CARGO_BIN_EXE_voxid")
}

#[test]
fn adr0182_i3_a2_service_templates_and_bootstrap_log_wiring() {
    let bin = Path::new("/usr/local/bin/voxid");
    let cfg = Path::new("/Users/u/config.toml");
    let rt = Path::new("/tmp/voxid-rt");
    let env_logs = Path::new("/custom/env-logs");
    let boot_logs = Path::new("/Users/u/Library/Logs/voxid & test");

    // Backward-compatible wrappers omit log directives.
    let plist_compat = render_macos_launch_agent_plist(bin, cfg, Some(rt));
    assert!(!plist_compat.contains("StandardOutPath"));
    assert!(!plist_compat.contains("VOXID_LOG_DIR"));

    // Explicit env_log_dir and bootstrap_log_dir are separated and XML-escaped.
    let plist = render_macos_launch_agent_plist_with_log_dir(
        bin,
        cfg,
        Some(rt),
        Some(env_logs),
        Some(boot_logs),
    );
    assert!(plist.contains("<key>VOXID_LOG_DIR</key>\n    <string>/custom/env-logs</string>"));
    let expected_boot = boot_logs
        .join("daemon-bootstrap.log")
        .to_string_lossy()
        .replace('&', "&amp;");
    assert!(plist.contains(&format!(
        "<key>StandardOutPath</key>\n  <string>{expected_boot}</string>"
    )));
    assert!(plist.contains(&format!(
        "<key>StandardErrorPath</key>\n  <string>{expected_boot}</string>"
    )));

    let unit_compat = render_linux_systemd_daemon_unit(bin, cfg, Some(rt));
    assert!(!unit_compat.contains("StandardOutput="));
    assert!(!unit_compat.contains("VOXID_LOG_DIR"));

    let linux_boot = Path::new("/home/u/.local/state/voxid");
    let unit = render_linux_systemd_daemon_unit_with_log_dir(
        bin,
        cfg,
        Some(rt),
        Some(env_logs),
        Some(linux_boot),
    );
    let expected_linux_boot = linux_boot
        .join("daemon-bootstrap.log")
        .to_string_lossy()
        .into_owned();
    assert!(unit.contains("Environment=\"VOXID_LOG_DIR=/custom/env-logs\""));
    assert!(unit.contains(&format!("StandardOutput=append:{expected_linux_boot}")));
    assert!(unit.contains(&format!("StandardError=append:{expected_linux_boot}")));

    // `daemon install --dry-run` propagates VOXID_LOG_DIR and StandardOutPath/StandardOutput.
    let dir = unique_temp_dir("install-dry");
    let cfg_path = dir.join("config.toml");
    fs::write(&cfg_path, "schema_version = 1\n").unwrap();
    let custom_logs = dir.join("my-logs");
    let output = Command::new(voxid_bin())
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", dir.join("xdg-cfg"))
        .env("VOXID_LOG_DIR", &custom_logs)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "install",
            "--dry-run",
        ])
        .output()
        .expect("run daemon install --dry-run");
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    #[cfg(unix)]
    {
        assert!(stdout.contains("VOXID_LOG_DIR"), "stdout={stdout}");
        assert!(stdout.contains("daemon-bootstrap.log"), "stdout={stdout}");
    }
    #[cfg(windows)]
    {
        assert!(stdout.contains("VoxidEngine.xml"), "stdout={stdout}");
    }

    // `daemon install --no-start` creates log dir with 0o700 on Unix.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let install_out = Command::new(voxid_bin())
            .env("HOME", &dir)
            .env("XDG_CONFIG_HOME", dir.join("xdg-cfg"))
            .env("VOXID_LOG_DIR", &custom_logs)
            .args([
                "--config",
                &cfg_path.display().to_string(),
                "daemon",
                "install",
                "--no-start",
            ])
            .output()
            .expect("run daemon install --no-start");
        assert!(
            install_out.status.success(),
            "stderr={}",
            String::from_utf8_lossy(&install_out.stderr)
        );
        let mode = fs::metadata(&custom_logs).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0182_i8_a6_daemon_logs_lines_tail_bootstrap_path_and_missing() {
    let dir = unique_temp_dir("logs-cli");
    let log_dir = dir.join("logs");
    fs::create_dir_all(&log_dir).unwrap();
    let cfg_path = dir.join("missing-config.toml");
    let main_log = log_dir.join("daemon.log");
    let boot_log = log_dir.join("daemon-bootstrap.log");

    // `voxid daemon --help` lists `logs`.
    let daemon_help = Command::new(voxid_bin())
        .args(["daemon", "--help"])
        .output()
        .expect("daemon --help");
    assert!(daemon_help.status.success());
    let daemon_help_txt = String::from_utf8_lossy(&daemon_help.stdout);
    assert!(daemon_help_txt.contains("logs"), "help={daemon_help_txt}");

    // `voxid daemon logs --help` hides --tail alias and matches documented flags.
    let logs_help = Command::new(voxid_bin())
        .args(["daemon", "logs", "--help"])
        .output()
        .expect("daemon logs --help");
    assert!(logs_help.status.success());
    let logs_help_txt = String::from_utf8_lossy(&logs_help.stdout);
    assert!(logs_help_txt.contains("--lines"));
    assert!(logs_help_txt.contains("--follow"));
    assert!(logs_help_txt.contains("--bootstrap"));
    assert!(logs_help_txt.contains("--path"));
    assert!(
        !logs_help_txt.contains("--tail"),
        "alias --tail must be hidden: {logs_help_txt}"
    );

    // Missing file: body print warns on stderr and exits 0.
    let missing_out = Command::new(voxid_bin())
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("APPDATA")
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
        ])
        .output()
        .expect("daemon logs missing");
    assert!(missing_out.status.success());
    assert!(missing_out.stdout.is_empty());
    assert!(!missing_out.stderr.is_empty());

    // `--path --follow` takes --path precedence, prints resolved path, exits 0 without hanging.
    let path_out = Command::new(voxid_bin())
        .env_remove("HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("APPDATA")
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
            "--path",
            "--follow",
        ])
        .output()
        .expect("daemon logs --path --follow");
    assert!(path_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&path_out.stdout).trim(),
        main_log.display().to_string()
    );

    // 0-line file.
    fs::write(&main_log, "").unwrap();
    let zero_out = Command::new(voxid_bin())
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
            "--lines",
            "10",
        ])
        .output()
        .unwrap();
    assert!(zero_out.status.success());
    assert!(zero_out.stdout.is_empty());

    // 1-line file without trailing newline.
    fs::write(&main_log, "single-line").unwrap();
    let one_out = Command::new(voxid_bin())
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
            "--lines",
            "10",
        ])
        .output()
        .unwrap();
    assert!(one_out.status.success());
    assert_eq!(String::from_utf8_lossy(&one_out.stdout), "single-line");

    // 100-line file with --lines 10, --tail 5, and --lines 0.
    let lines: String = (1..=100).map(|i| format!("line-{i}\n")).collect();
    fs::write(&main_log, &lines).unwrap();
    let last10 = Command::new(voxid_bin())
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
            "--lines",
            "10",
        ])
        .output()
        .unwrap();
    assert!(last10.status.success());
    let last10_txt = String::from_utf8_lossy(&last10.stdout);
    assert_eq!(last10_txt.lines().count(), 10);
    assert_eq!(last10_txt.lines().next(), Some("line-91"));
    assert_eq!(last10_txt.lines().last(), Some("line-100"));

    let tail5 = Command::new(voxid_bin())
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
            "--tail",
            "5",
        ])
        .output()
        .unwrap();
    assert!(tail5.status.success());
    assert_eq!(String::from_utf8_lossy(&tail5.stdout).lines().count(), 5);

    let n0 = Command::new(voxid_bin())
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
            "--lines",
            "0",
        ])
        .output()
        .unwrap();
    assert!(n0.status.success());
    assert!(n0.stdout.is_empty());

    // --bootstrap reads daemon-bootstrap.log.
    fs::write(&boot_log, "boot-1\nboot-2\n").unwrap();
    let boot_out = Command::new(voxid_bin())
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
            "--bootstrap",
        ])
        .output()
        .unwrap();
    assert!(boot_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&boot_out.stdout),
        "boot-1\nboot-2\n"
    );

    // Corrupt config.toml emits warning and falls back to VOXID_LOG_DIR.
    let bad_cfg = dir.join("bad-config.toml");
    fs::write(&bad_cfg, "not valid toml = [").unwrap();
    let bad_out = Command::new(voxid_bin())
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &bad_cfg.display().to_string(),
            "daemon",
            "logs",
            "--lines",
            "2",
        ])
        .output()
        .unwrap();
    assert!(bad_out.status.success());
    assert!(!bad_out.stderr.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&bad_out.stdout),
        "line-99\nline-100\n"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0182_i8_a6_daemon_logs_follow_appends_and_rotation() {
    let dir = unique_temp_dir("logs-follow");
    let log_dir = dir.join("logs");
    fs::create_dir_all(&log_dir).unwrap();
    let cfg_path = dir.join("missing.toml");
    let main_log = log_dir.join("daemon.log");
    fs::write(&main_log, "initial-old\n").unwrap();

    let mut child = Command::new(voxid_bin())
        .env("VOXID_LOG_DIR", &log_dir)
        .args([
            "--config",
            &cfg_path.display().to_string(),
            "daemon",
            "logs",
            "--follow",
            "--lines",
            "0",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon logs --follow");

    let stdout = child.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);

    // Wait briefly for follower to open initial file at EOF.
    std::thread::sleep(Duration::from_millis(300));

    // 1) Append line.
    let mut f = fs::OpenOptions::new().append(true).open(&main_log).unwrap();
    writeln!(f, "appended-line-1").unwrap();
    f.flush().unwrap();
    drop(f);

    let mut line = String::new();
    let read1 = reader.read_line(&mut line).expect("read appended line");
    assert!(read1 > 0);
    assert_eq!(line, "appended-line-1\n");

    // 2) Rotate (rename + create new inode).
    let backup = log_dir.join("daemon.log.1");
    fs::rename(&main_log, &backup).unwrap();
    fs::write(&main_log, "after-rotation-line-2\n").unwrap();

    line.clear();
    let read2 = reader.read_line(&mut line).expect("read rotated line");
    assert!(read2 > 0);
    assert_eq!(line, "after-rotation-line-2\n");

    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&dir);
}
