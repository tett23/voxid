//! root ADR 0242 I5: `voxid daemon stop` stops the service and the running engine.

#![cfg(not(target_arch = "wasm32"))]

mod common;

use std::fs;
use std::process::Stdio;
use std::time::{Duration, Instant};

use voxid::daemon::DaemonServiceKind;
use voxid::engine::is_runtime_lock_held;

use common::{isolated_voxid, service_command_log};

#[test]
fn adr0242_i5_stop_ends_an_engine_the_service_did_not_start() {
    let root = std::env::temp_dir().join(format!("vx242-dstop-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let config = root.join("config.toml");
    voxid::fs::save_config(&config, &voxid::config::VoxidConfig::default()).unwrap();
    let voxid = || {
        let mut command = isolated_voxid(&root);
        command
            .env("VOXID_TEST_SHM_FILE", root.join("audio.shm"))
            .env(
                "VOXID_TELEMETRY_SHM_NAME",
                format!("file:{}", root.join("telemetry.shm").display()),
            )
            .arg("--config")
            .arg(&config);
        command
    };
    let mut engine = voxid()
        .args(["run", "--foreground"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let endpoint = voxid::engine::engine_endpoint(&root.join("rt"));
    let deadline = Instant::now() + Duration::from_secs(60);
    while voxid::engine::send_ipc_request(&endpoint, &voxid::engine::IpcRequest::Status).is_err() {
        if Instant::now() >= deadline {
            let _ = engine.kill();
            panic!("the engine did not start");
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let install = voxid()
        .args(["daemon", "install", "--no-start"])
        .output()
        .unwrap();
    assert!(install.status.success(), "{install:?}");
    let _ = fs::remove_file(service_command_log(&root));
    let stop = voxid().args(["daemon", "stop"]).output().unwrap();
    assert!(stop.status.success(), "{stop:?}");

    let deadline = Instant::now() + Duration::from_secs(60);
    while engine.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = engine.kill();
            panic!("the engine still runs after `daemon stop`");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!is_runtime_lock_held(&root.join("rt")));
    // The isolated plist is not the login user's, so macOS must not touch launchd (ADR 0224).
    let expected = match DaemonServiceKind::current() {
        DaemonServiceKind::MacOsLaunchAgent => "",
        DaemonServiceKind::LinuxSystemdUser => {
            "systemctl --user stop voxid-engine.service\nsystemctl --user stop voxid-player.service\n"
        }
        DaemonServiceKind::WindowsUserTask => {
            "schtasks /End /TN VoxidEngine\nschtasks /End /TN VoxidPlayer\n"
        }
    };
    assert_eq!(
        fs::read_to_string(service_command_log(&root)).unwrap_or_default(),
        expected
    );
    let _ = fs::remove_dir_all(&root);
}
