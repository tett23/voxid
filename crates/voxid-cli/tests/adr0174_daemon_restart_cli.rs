mod common;

use std::path::Path;

use voxid::daemon::{
    DaemonRestartStep, DaemonServiceKind, LINUX_DAEMON_UNIT_FILENAME, MACOS_LAUNCH_AGENT_LABEL,
    WINDOWS_TASK_NAME, check_daemon_privilege, plan_daemon_restart_for_uid,
};
use voxid::driver::{EXIT_NOPERM, Privilege};

use common::{isolated_voxid, shared_root};

#[test]
fn adr0174_i6_a3_daemon_restart_refuses_root() {
    assert_eq!(check_daemon_privilege(Privilege::Root), Err(EXIT_NOPERM));
    assert_eq!(check_daemon_privilege(Privilege::User), Ok(()));

    let daemon_help = isolated_voxid(&shared_root())
        .args(["daemon", "--help"])
        .output()
        .expect("run voxid daemon --help");
    assert!(daemon_help.status.success());
    let daemon_help_text = String::from_utf8_lossy(&daemon_help.stdout);
    assert!(
        daemon_help_text.contains("restart")
            && daemon_help_text.contains("Restart the resident audio daemon"),
        "expected restart entry in `voxid daemon --help`, got:\n{daemon_help_text}"
    );

    let restart_help = isolated_voxid(&shared_root())
        .args(["daemon", "restart", "--help"])
        .output()
        .expect("run voxid daemon restart --help");
    assert!(restart_help.status.success());
    let restart_help_text = String::from_utf8_lossy(&restart_help.stdout);
    assert!(
        restart_help_text.contains("Restart the resident audio daemon"),
        "unexpected restart help:\n{restart_help_text}"
    );
    assert!(
        restart_help_text
            .replace("voxid.exe", "voxid")
            .contains("Usage: voxid daemon restart"),
        "unexpected restart help usage:\n{restart_help_text}"
    );
    assert!(
        restart_help_text.contains("exit 77"),
        "expected root exit 77 note in help:\n{restart_help_text}"
    );
}

#[test]
fn adr0174_a3_plan_daemon_restart_cross_platform() {
    let bin = Path::new("/usr/local/bin/voxid");
    let cfg = Path::new("/Users/alice/.config/voxid/config.toml");

    // macOS with LaunchAgent installed: kickstart -k with bootstrap fallback.
    let mac_svc = Path::new("/Users/alice/Library/LaunchAgents/com.voxid.engine.plist");
    let mac_installed = plan_daemon_restart_for_uid(
        DaemonServiceKind::MacOsLaunchAgent,
        true,
        mac_svc,
        bin,
        cfg,
        false,
        501,
    );
    assert_eq!(mac_installed.len(), 5);
    assert_eq!(mac_installed[0], DaemonRestartStep::WaitForStartup);
    assert_eq!(mac_installed[1], DaemonRestartStep::SendIpcShutdown);
    assert_eq!(mac_installed[2], DaemonRestartStep::WaitForExit);
    assert_eq!(
        mac_installed[3],
        DaemonRestartStep::RunCommand {
            program: "launchctl".to_string(),
            args: vec![
                "kickstart".to_string(),
                "-k".to_string(),
                format!("gui/501/{MACOS_LAUNCH_AGENT_LABEL}"),
            ],
            fallback_command: Some((
                "launchctl".to_string(),
                vec![
                    "bootstrap".to_string(),
                    "gui/501".to_string(),
                    mac_svc.display().to_string(),
                ],
            )),
        }
    );
    assert_eq!(mac_installed[4], DaemonRestartStep::WaitForHello);

    // macOS without LaunchAgent: detached spawn.
    let mac_detached = plan_daemon_restart_for_uid(
        DaemonServiceKind::MacOsLaunchAgent,
        false,
        mac_svc,
        bin,
        cfg,
        false,
        501,
    );
    assert_eq!(
        mac_detached,
        vec![
            DaemonRestartStep::WaitForStartup,
            DaemonRestartStep::SendIpcShutdown,
            DaemonRestartStep::WaitForExit,
            DaemonRestartStep::SpawnDetached {
                voxid_bin: bin.to_path_buf(),
                config_path: cfg.to_path_buf(),
                allow_missing_config: false,
            },
            DaemonRestartStep::WaitForHello,
        ]
    );

    // Linux with systemd --user unit installed: systemctl --user restart.
    let linux_svc = Path::new("/home/alice/.config/systemd/user/voxid-engine.service");
    let linux_installed = plan_daemon_restart_for_uid(
        DaemonServiceKind::LinuxSystemdUser,
        true,
        linux_svc,
        bin,
        cfg,
        false,
        1000,
    );
    assert_eq!(
        linux_installed,
        vec![
            DaemonRestartStep::WaitForStartup,
            DaemonRestartStep::SendIpcShutdown,
            DaemonRestartStep::WaitForExit,
            DaemonRestartStep::RunCommand {
                program: "systemctl".to_string(),
                args: vec![
                    "--user".to_string(),
                    "restart".to_string(),
                    LINUX_DAEMON_UNIT_FILENAME.to_string(),
                ],
                fallback_command: None,
            },
            DaemonRestartStep::WaitForHello,
        ]
    );

    // Linux without unit: detached spawn.
    let linux_detached = plan_daemon_restart_for_uid(
        DaemonServiceKind::LinuxSystemdUser,
        false,
        linux_svc,
        bin,
        cfg,
        false,
        1000,
    );
    assert_eq!(
        linux_detached[3],
        DaemonRestartStep::SpawnDetached {
            voxid_bin: bin.to_path_buf(),
            config_path: cfg.to_path_buf(),
            allow_missing_config: false,
        }
    );

    // Windows with Task Scheduler task installed: schtasks /End then /Run.
    let win_svc = Path::new(r"C:\Users\alice\AppData\Roaming\voxid\VoxidEngine.xml");
    let win_installed = plan_daemon_restart_for_uid(
        DaemonServiceKind::WindowsUserTask,
        true,
        win_svc,
        bin,
        cfg,
        false,
        0,
    );
    assert_eq!(
        win_installed,
        vec![
            DaemonRestartStep::WaitForStartup,
            DaemonRestartStep::SendIpcShutdown,
            DaemonRestartStep::WaitForExit,
            DaemonRestartStep::RunCommand {
                program: "schtasks".to_string(),
                args: vec![
                    "/End".to_string(),
                    "/TN".to_string(),
                    WINDOWS_TASK_NAME.to_string(),
                ],
                fallback_command: None,
            },
            DaemonRestartStep::RunCommand {
                program: "schtasks".to_string(),
                args: vec![
                    "/Run".to_string(),
                    "/TN".to_string(),
                    WINDOWS_TASK_NAME.to_string(),
                ],
                fallback_command: None,
            },
            DaemonRestartStep::WaitForHello,
        ]
    );

    // Windows without task: detached spawn.
    let win_detached = plan_daemon_restart_for_uid(
        DaemonServiceKind::WindowsUserTask,
        false,
        win_svc,
        bin,
        cfg,
        false,
        0,
    );
    assert_eq!(
        win_detached[3],
        DaemonRestartStep::SpawnDetached {
            voxid_bin: bin.to_path_buf(),
            config_path: cfg.to_path_buf(),
            allow_missing_config: false,
        }
    );
}
