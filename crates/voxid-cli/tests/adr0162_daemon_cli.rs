use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use voxid::daemon::{
    DaemonServiceKind, check_daemon_privilege, check_legacy_linux_service_warning,
    linux_daemon_unit_path, macos_launch_agent_path, render_linux_systemd_daemon_unit,
    render_macos_launch_agent_plist, render_windows_user_task_xml, windows_hkcu_run_fallback_args,
    windows_schtasks_create_args,
};
use voxid::driver::{EXIT_NOPERM, Privilege, systemd_user_unit_path};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = PathBuf::from("/tmp").join(format!("vx162c-{label}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0162_i1_a1_daemon_install_and_start_refuse_root() {
    assert_eq!(check_daemon_privilege(Privilege::Root), Err(EXIT_NOPERM));
    assert_eq!(check_daemon_privilege(Privilege::User), Ok(()));
}

#[test]
fn adr0162_a1_render_macos_plist_linux_unit_and_windows_task() {
    let bin = Path::new("/usr/local/bin/voxid");
    let cfg = Path::new("/Users/alice/.config/voxid/config.toml");
    let rt = Path::new("/tmp/voxid-501");

    // macOS LaunchAgent plist
    let plist_path = macos_launch_agent_path(Some("/Users/alice")).unwrap();
    assert!(plist_path.ends_with("Library/LaunchAgents/com.voxid.engine.plist"));
    let plist = render_macos_launch_agent_plist(bin, cfg, Some(rt));
    assert!(plist.contains("<string>com.voxid.engine</string>"));
    assert!(plist.contains("<key>RunAtLoad</key>"));
    assert!(plist.contains("<key>KeepAlive</key>"));
    assert!(plist.contains("<key>SuccessfulExit</key>"));
    assert!(plist.contains("<false/>"));
    assert!(plist.contains("VOXID_RUNTIME_DIR"));
    assert!(plist.contains("<string>--foreground</string>"));

    // Linux systemd --user unit
    let unit_path = linux_daemon_unit_path(Some("/home/alice/.xdg"), Some("/home/alice")).unwrap();
    assert_eq!(
        unit_path,
        PathBuf::from("/home/alice/.xdg/systemd/user/voxid-engine.service")
    );
    let unit = render_linux_systemd_daemon_unit(bin, cfg, Some(rt));
    assert!(unit.contains("Restart=on-failure"));
    assert!(unit.contains("WantedBy=default.target"));
    assert!(unit.contains("run --foreground"));

    // Windows non-elevated Task Scheduler XML + HKCU Run fallback
    let xml = render_windows_user_task_xml(bin, cfg);
    assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
    assert!(xml.contains("<LogonType>InteractiveToken</LogonType>"));
    assert!(xml.contains("<RestartOnFailure>"));
    let schtasks_args = windows_schtasks_create_args(Path::new(r"C:\voxid\VoxidEngine.xml"));
    assert!(schtasks_args.contains(&"VoxidEngine".to_string()));
    let reg_args = windows_hkcu_run_fallback_args(bin, cfg);
    assert!(
        reg_args
            .iter()
            .any(|a| a.contains(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run"))
    );

    // Legacy ADR 0008 voxid.service detection warning
    let fake_home = temp_dir("legacy-svc");
    let legacy_path = systemd_user_unit_path(None, fake_home.to_str()).unwrap();
    fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
    fs::write(&legacy_path, "[Unit]\nDescription=legacy\n").unwrap();
    let warn = check_legacy_linux_service_warning(None, fake_home.to_str());
    assert!(
        warn.as_deref()
            .is_some_and(|w| w.contains("voxid.service") && w.contains("voxid-engine.service")),
        "expected legacy migration warning, got {warn:?}"
    );

    // Dry-run via real CLI binary leaves filesystem untouched.
    let voxid_bin = env!("CARGO_BIN_EXE_voxid");
    let dry_home = temp_dir("dry-run-home");
    let out = Command::new(voxid_bin)
        .env("HOME", &dry_home)
        .env("XDG_CONFIG_HOME", dry_home.join(".config"))
        .args([
            "--config",
            cfg.to_str().unwrap(),
            "daemon",
            "install",
            "--dry-run",
            "--no-start",
        ])
        .output()
        .expect("run voxid daemon install --dry-run");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    match DaemonServiceKind::current() {
        DaemonServiceKind::MacOsLaunchAgent => assert!(stdout.contains("com.voxid.engine")),
        DaemonServiceKind::LinuxSystemdUser => assert!(stdout.contains("Restart=on-failure")),
        DaemonServiceKind::WindowsUserTask => assert!(stdout.contains("LeastPrivilege")),
    }
    assert!(
        fs::read_dir(&dry_home).unwrap().next().is_none(),
        "--dry-run must not write any files"
    );

    // Verify `voxid daemon --help` mentions unprivileged daemon and subcommands.
    let help = Command::new(voxid_bin)
        .args(["daemon", "--help"])
        .output()
        .expect("run voxid daemon --help");
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("install"));
    assert!(help_text.contains("uninstall"));
    assert!(help_text.contains("start"));
    assert!(help_text.contains("stop"));
    assert!(help_text.contains("status"));

    let _ = fs::remove_dir_all(&fake_home);
    let _ = fs::remove_dir_all(&dry_home);
}

#[cfg(unix)]
#[test]
fn adr0162_a1_daemon_lifecycle_start_status_stop() {
    let dir = temp_dir("lifecycle");
    let home = dir.join("home");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let shm_file = dir.join("telemetry.shm");
    let audio_shm_file = dir.join("audio.shm");
    fs::create_dir_all(&home).unwrap();
    voxid::fs::save_config(&cfg_path, &voxid::config::VoxidConfig::default()).unwrap();

    let voxid_bin = env!("CARGO_BIN_EXE_voxid");

    // Start daemon via `voxid engine serve --foreground` alias with isolated runtime & SHM.
    let mut child = Command::new(voxid_bin)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("VOXID_RUNTIME_DIR", &rt_dir)
        .env(
            "VOXID_TELEMETRY_SHM_NAME",
            format!("file:{}", shm_file.display()),
        )
        .env("VOXID_TEST_SHM_FILE", &audio_shm_file)
        .args(["--config", cfg_path.to_str().unwrap(), "engine", "serve"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn voxid engine serve");

    // Wait for `voxid daemon status --format json` to report running=true.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut saw_running = false;
    while std::time::Instant::now() < deadline {
        let out = Command::new(voxid_bin)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("VOXID_RUNTIME_DIR", &rt_dir)
            .args([
                "--config",
                cfg_path.to_str().unwrap(),
                "daemon",
                "status",
                "--format",
                "json",
            ])
            .output()
            .expect("run status");
        if out.status.success()
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
            && val.get("running").and_then(|v| v.as_bool()) == Some(true)
        {
            assert_eq!(
                val.get("ipc_protocol_version").and_then(|v| v.as_u64()),
                Some(u64::from(voxid::engine::IPC_PROTOCOL_VERSION))
            );
            saw_running = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(saw_running, "daemon did not become ready within timeout");

    // Stop cleanly via `voxid daemon stop`.
    let stop_out = Command::new(voxid_bin)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("VOXID_RUNTIME_DIR", &rt_dir)
        .args(["--config", cfg_path.to_str().unwrap(), "daemon", "stop"])
        .output()
        .expect("run stop");
    assert!(stop_out.status.success());

    // Confirm child process exits.
    let exit_deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(_status) = child.try_wait().unwrap() {
            break;
        }
        if std::time::Instant::now() >= exit_deadline {
            let _ = child.kill();
            panic!("daemon did not exit after `voxid daemon stop`");
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    let _ = fs::remove_dir_all(&dir);
}
