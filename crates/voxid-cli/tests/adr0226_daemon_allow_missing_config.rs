//! root ADR 0226 `I8`: `voxid run --allow-missing-config` starts without
//! `config.toml` and never creates it; without the flag the daemon still fails.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::engine::{IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, engine_endpoint};

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir = std::env::temp_dir().join(format!("vx226-{label}-{}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn isolated(cmd: &mut Command, dir: &Path) {
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    cmd.env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("LOCALAPPDATA", home.join("AppData").join("Local"))
        .env("VOXID_LOG_DIR", dir.join("logs"))
        .env("VOXID_RUNTIME_DIR", dir.join("rt"))
        .env(
            "VOXID_TELEMETRY_SHM_NAME",
            format!("file:{}", dir.join("telemetry.shm").display()),
        )
        .env("VOXID_TEST_SHM_FILE", dir.join("audio.shm"));
}

fn wait_for_hello(rt: &Path, child: &mut Child) -> bool {
    let endpoint = engine_endpoint(rt);
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            return false;
        }
        if let Ok(IpcResponse::Hello { .. }) = voxid::engine::send_ipc_request(
            &endpoint,
            &IpcRequest::Hello {
                protocol_version: IPC_PROTOCOL_VERSION,
            },
        ) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn wait_exit(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if child.try_wait().unwrap().is_some() {
            return;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("daemon did not exit after Shutdown");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn adr0226_i8_daemon_starts_without_config_file() {
    let dir = temp_dir("allow-missing");
    let cfg = dir.join("config.toml");
    let rt = dir.join("rt");
    let voxid_bin = env!("CARGO_BIN_EXE_voxid");

    let mut cmd = Command::new(voxid_bin);
    isolated(&mut cmd, &dir);
    let mut child = cmd
        .args([
            "--config",
            cfg.to_str().unwrap(),
            "run",
            "--foreground",
            "--allow-missing-config",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn voxid run --allow-missing-config");

    let ready = wait_for_hello(&rt, &mut child);
    if !ready {
        let _ = child.kill();
    }
    assert!(ready, "daemon must answer Hello without config.toml");
    let _ = voxid::engine::send_ipc_request(engine_endpoint(&rt), &IpcRequest::Shutdown);
    wait_exit(&mut child);
    assert!(
        !cfg.exists(),
        "--allow-missing-config must not create config.toml"
    );

    // `voxid engine serve` accepts the same flag.
    let mut cmd = Command::new(voxid_bin);
    isolated(&mut cmd, &dir);
    let mut serve = cmd
        .args([
            "--config",
            cfg.to_str().unwrap(),
            "engine",
            "serve",
            "--allow-missing-config",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn voxid engine serve --allow-missing-config");
    let ready = wait_for_hello(&rt, &mut serve);
    if !ready {
        let _ = serve.kill();
    }
    assert!(ready, "engine serve must answer Hello without config.toml");
    let _ = voxid::engine::send_ipc_request(engine_endpoint(&rt), &IpcRequest::Shutdown);
    wait_exit(&mut serve);
    assert!(!cfg.exists());

    // Without the flag the daemon still fails (root ADR 0218 section 1).
    let mut cmd = Command::new(voxid_bin);
    isolated(&mut cmd, &dir);
    let out = cmd
        .args(["--config", cfg.to_str().unwrap(), "run", "--foreground"])
        .output()
        .expect("run voxid run without flag");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("does not exist"), "stderr: {stderr}");
    assert!(!cfg.exists());

    let _ = fs::remove_dir_all(&dir);
}
