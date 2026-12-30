//! Root ADR 0262: the service of the player is installed, stopped, and removed with that of the
//! daemon. Service manager commands are recorded, not run (root ADR 0224).

#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::fs;
use std::path::PathBuf;

use common::{isolated_voxid, service_command_log};
use voxid::daemon::{DaemonServiceKind, ServiceRole, service_path};

#[test]
fn adr0262_player_service_goes_with_the_daemon() {
    let root = std::env::temp_dir().join(format!("vxps-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let config = root.join("config.toml");
    voxid::fs::save_config(&config, &voxid::config::VoxidConfig::default()).unwrap();
    let run = |args: &[&str]| {
        let output = isolated_voxid(&root)
            .arg("--config")
            .arg(&config)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let recorded = || fs::read_to_string(service_command_log(&root)).unwrap_or_default();
    let home = root.join("home");
    let path_of = |role| -> PathBuf {
        service_path(
            role,
            DaemonServiceKind::current(),
            home.join(".config").to_str(),
            home.to_str(),
            home.join("AppData").join("Roaming").to_str(),
        )
        .unwrap()
    };
    let (daemon, player) = (path_of(ServiceRole::Daemon), path_of(ServiceRole::Player));

    let text = run(&["daemon", "install", "--dry-run"]);
    assert!(text.to_lowercase().contains("player"), "{text}");
    assert!(!daemon.exists() && !player.exists());

    // Registering starts nothing here, so nothing has read or moved the items yet.
    run(&["daemon", "install", "--no-start"]);
    assert!(daemon.exists() && player.exists());
    assert!(!root.join("player.toml").exists());
    let commands = recorded();
    match DaemonServiceKind::current() {
        // `launchctl` is skipped outside the home of the login user.
        DaemonServiceKind::MacOsLaunchAgent => assert_eq!(commands, ""),
        DaemonServiceKind::LinuxSystemdUser => assert!(
            commands.contains("systemctl --user enable voxid-player.service\n"),
            "{commands}"
        ),
        DaemonServiceKind::WindowsUserTask => {
            assert!(
                commands.contains("schtasks /Create /TN VoxidPlayer"),
                "{commands}"
            );
        }
    }

    // A stop leaves both registered for the next login.
    run(&["player", "install", "--no-start"]);
    run(&["daemon", "stop"]);
    assert!(daemon.exists() && player.exists());

    run(&["daemon", "uninstall"]);
    assert!(!daemon.exists() && !player.exists());
    let commands = recorded();
    match DaemonServiceKind::current() {
        DaemonServiceKind::MacOsLaunchAgent => assert_eq!(commands, ""),
        DaemonServiceKind::LinuxSystemdUser => assert!(
            commands.contains("systemctl --user disable --now voxid-player.service\n"),
            "{commands}"
        ),
        DaemonServiceKind::WindowsUserTask => {
            assert!(
                commands.contains("schtasks /Delete /TN VoxidPlayer /F"),
                "{commands}"
            );
        }
    }
    let _ = fs::remove_dir_all(&root);
}
