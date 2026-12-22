//! root ADR 0242: the OS services start a daemon that waits for the engine lock (I4), and
//! `voxid daemon stop` keeps a waiting daemon from taking over (I5).

#![cfg(not(target_arch = "wasm32"))]

use std::path::Path;

use voxid::daemon::{
    DaemonServiceKind, DaemonStopStep, plan_daemon_stop, render_linux_systemd_daemon_unit,
    render_macos_launch_agent_plist, render_windows_user_task_xml, windows_hkcu_run_fallback_args,
};

#[test]
fn adr0242_i4_every_service_definition_waits_for_the_lock() {
    let bin = Path::new("/opt/voxid");
    let cfg = Path::new("/home/a/config.toml");

    let plist: String = render_macos_launch_agent_plist(bin, cfg, None)
        .lines()
        .map(str::trim)
        .collect();
    assert!(
        plist.contains(
            "<string>run</string><string>--foreground</string><string>--wait-for-lock</string></array>"
        ),
        "{plist}"
    );
    let unit = render_linux_systemd_daemon_unit(bin, cfg, None);
    assert!(
        unit.contains(
            "ExecStart=/opt/voxid --config /home/a/config.toml run --foreground --wait-for-lock\n"
        ),
        "{unit}"
    );
    let task = render_windows_user_task_xml(bin, cfg);
    assert!(
        task.contains("run --foreground --wait-for-lock</Arguments>"),
        "{task}"
    );
    let run_key = windows_hkcu_run_fallback_args(bin, cfg);
    assert!(
        run_key
            .iter()
            .any(|arg| arg.ends_with("run --foreground --wait-for-lock")),
        "{run_key:?}"
    );
}

#[test]
fn adr0242_i5_stop_plan_never_lets_a_waiting_daemon_take_over() {
    use DaemonStopStep::{SendIpcShutdown, StopService};

    for kind in [
        DaemonServiceKind::MacOsLaunchAgent,
        DaemonServiceKind::LinuxSystemdUser,
    ] {
        assert_eq!(
            plan_daemon_stop(kind, true),
            [StopService, SendIpcShutdown],
            "{kind:?}"
        );
    }
    // `schtasks /End` kills the process, so an engine started by the task is asked first.
    assert_eq!(
        plan_daemon_stop(DaemonServiceKind::WindowsUserTask, true),
        [SendIpcShutdown, StopService]
    );
    for kind in [
        DaemonServiceKind::MacOsLaunchAgent,
        DaemonServiceKind::LinuxSystemdUser,
        DaemonServiceKind::WindowsUserTask,
    ] {
        assert_eq!(plan_daemon_stop(kind, false), [SendIpcShutdown], "{kind:?}");
    }
}
