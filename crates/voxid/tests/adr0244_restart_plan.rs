//! root ADR 0244: the restart plan without `config.toml` (I2) and with it (I3).

#![cfg(not(target_arch = "wasm32"))]

use std::path::Path;

use voxid::daemon::{DaemonRestartStep, DaemonServiceKind, plan_daemon_restart_for_uid};

const KINDS: [DaemonServiceKind; 3] = [
    DaemonServiceKind::MacOsLaunchAgent,
    DaemonServiceKind::LinuxSystemdUser,
    DaemonServiceKind::WindowsUserTask,
];

fn plan(kind: DaemonServiceKind, installed: bool, config_missing: bool) -> Vec<DaemonRestartStep> {
    plan_daemon_restart_for_uid(
        kind,
        installed,
        Path::new("/svc"),
        Path::new("/bin/voxid"),
        Path::new("/cfg/config.toml"),
        config_missing,
        501,
    )
}

fn detached(allow_missing_config: bool) -> DaemonRestartStep {
    DaemonRestartStep::SpawnDetached {
        voxid_bin: "/bin/voxid".into(),
        config_path: "/cfg/config.toml".into(),
        allow_missing_config,
    }
}

#[test]
fn adr0244_i2_missing_config_starts_detached_without_the_service() {
    use DaemonRestartStep::{
        RunCommand, SendIpcShutdown, WaitForExit, WaitForHello, WaitForStartup,
    };

    for kind in KINDS {
        for installed in [false, true] {
            let mut expected = vec![WaitForStartup, SendIpcShutdown, WaitForExit];
            // `schtasks /End` stops the task and does not start it.
            if installed && kind == DaemonServiceKind::WindowsUserTask {
                expected.push(RunCommand {
                    program: "schtasks".to_string(),
                    args: ["/End", "/TN", "VoxidEngine"].map(String::from).to_vec(),
                    fallback_command: None,
                });
            }
            expected.extend([detached(true), WaitForHello]);
            assert_eq!(
                plan(kind, installed, true),
                expected,
                "{kind:?} {installed}"
            );
        }
    }
}

#[test]
fn adr0244_i3_existing_config_keeps_the_plan() {
    for kind in KINDS {
        assert!(plan(kind, false, false).contains(&detached(false)));
        let with_service = plan(kind, true, false);
        assert!(
            with_service.iter().any(
                |step| matches!(step, DaemonRestartStep::RunCommand { args, .. }
                    if args.iter().any(|a| ["kickstart", "restart", "/Run"].contains(&a.as_str())))
            ),
            "{with_service:?}"
        );
        for step in with_service {
            assert!(!matches!(step, DaemonRestartStep::SpawnDetached { .. }));
        }
    }
}
