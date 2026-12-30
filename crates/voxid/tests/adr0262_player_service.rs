//! Root ADR 0262: service definitions of the player. Nothing here reaches a service manager.

use std::path::{Path, PathBuf};

use voxid::daemon::{
    DaemonServiceKind, ServiceRole, daemon_service_path, render_service, run_key_args,
    schtasks_create_args, service_path,
};

const KINDS: [DaemonServiceKind; 3] = [
    DaemonServiceKind::MacOsLaunchAgent,
    DaemonServiceKind::LinuxSystemdUser,
    DaemonServiceKind::WindowsUserTask,
];

fn path(role: ServiceRole, kind: DaemonServiceKind) -> PathBuf {
    service_path(role, kind, None, Some("/home/a"), Some("/home/a/AppData")).unwrap()
}

fn definition(kind: DaemonServiceKind) -> String {
    let (bin, config) = (Path::new("/opt/voxid"), Path::new("/home/a/config.toml"));
    let logs = Some(Path::new("/home/a/logs"));
    // Windows joins these paths of other systems with its own separator.
    render_service(ServiceRole::Player, kind, bin, config, None, None, logs).replace('\\', "/")
}

#[test]
fn adr0262_player_service_has_its_own_names() {
    for kind in KINDS {
        let (daemon, player) = (
            path(ServiceRole::Daemon, kind),
            path(ServiceRole::Player, kind),
        );
        assert_eq!(
            daemon,
            daemon_service_path(kind, None, Some("/home/a"), Some("/home/a/AppData")).unwrap()
        );
        assert_ne!(daemon, player);
        assert_eq!(daemon.parent(), player.parent());
    }
    let create = schtasks_create_args(ServiceRole::Player, Path::new("p.xml"));
    assert!(create.contains(&"VoxidPlayer".to_string()), "{create:?}");
    let run_key = run_key_args(
        ServiceRole::Player,
        Path::new("voxid"),
        Path::new("config.toml"),
    );
    assert!(run_key.contains(&"VoxidPlayer".to_string()), "{run_key:?}");
    assert!(
        run_key.contains(&"\"voxid\" --config \"config.toml\" player run --wait".to_string()),
        "{run_key:?}"
    );
}

/// The same conditions as for the daemon: it waits for the lock (root ADR 0242), it starts again
/// after a crash, and it does not start without its file.
#[test]
fn adr0262_player_service_waits_and_comes_back() {
    let plist: String = definition(DaemonServiceKind::MacOsLaunchAgent)
        .lines()
        .map(str::trim)
        .collect();
    for part in [
        "<key>Label</key><string>com.voxid.player</string>",
        "<string>player</string><string>run</string><string>--wait</string></array>",
        "<key>KeepAlive</key><dict><key>PathState</key><dict><key>/home/a/player.toml</key><true/>",
        "/player.log</string>",
    ] {
        assert!(plist.contains(part), "{part} in {plist}");
    }
    let unit = definition(DaemonServiceKind::LinuxSystemdUser);
    for part in [
        "ConditionPathExists=/home/a/player.toml\n",
        "ExecStart=/opt/voxid --config /home/a/config.toml player run --wait\n",
        "Restart=on-failure\nRestartSec=2\n",
        "WantedBy=default.target\n",
    ] {
        assert!(unit.contains(part), "{part} in {unit}");
    }
    assert!(!unit.contains("pipewire"), "{unit}");
    let task = definition(DaemonServiceKind::WindowsUserTask);
    for part in [
        "player run --wait</Arguments>",
        "<RestartOnFailure>",
        "<LogonTrigger>",
        "<RunLevel>LeastPrivilege</RunLevel>",
    ] {
        assert!(task.contains(part), "{part} in {task}");
    }
}
