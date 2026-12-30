//! root ADR 0226 `I8`: `voxid run --allow-missing-config` starts without
//! `config.toml` and never creates it; without the flag the daemon still fails.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::engine::{IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, engine_endpoint};

use common::isolated_voxid;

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

fn isolated(dir: &Path) -> Command {
    let mut cmd = isolated_voxid(dir);
    cmd.env(
        "VOXID_TELEMETRY_SHM_NAME",
        format!("file:{}", dir.join("telemetry.shm").display()),
    )
    .env("VOXID_TEST_SHM_FILE", dir.join("audio.shm"));
    cmd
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

    let mut child = isolated(&dir)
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
    let mut serve = isolated(&dir)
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
    let out = isolated(&dir)
        .args(["--config", cfg.to_str().unwrap(), "run", "--foreground"])
        .output()
        .expect("run voxid run without flag");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("does not exist"), "stderr: {stderr}");
    assert!(!cfg.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(any(unix, windows))]
#[test]
fn adr0262_stream_discovery_is_opt_in_and_uses_a_fresh_epoch_after_a_crash() {
    use voxid::engine::STREAM_HELLO_PROTOCOL_VERSION;
    use voxid::stream_shm::StreamRegion;

    struct Daemon {
        child: Child,
        dir: PathBuf,
    }
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    // If a regression leaves a POSIX object after the forced exit, the test
    // still releases the one uniquely named object it deliberately abandoned.
    #[cfg(unix)]
    struct CleanupNamedMapping<'a>(&'a str);
    #[cfg(unix)]
    impl Drop for CleanupNamedMapping<'_> {
        fn drop(&mut self) {
            unsafe extern "C" {
                fn shm_unlink(name: *const std::ffi::c_char) -> std::ffi::c_int;
            }
            if self.0.starts_with('/')
                && let Ok(name) = std::ffi::CString::new(self.0)
            {
                // SAFETY: The C string identifies this isolated test's old mapping.
                let _ = unsafe { shm_unlink(name.as_ptr()) };
            }
        }
    }

    fn start(dir: &Path) -> Child {
        isolated(dir)
            .arg("--config")
            .arg(dir.join("config.toml"))
            .args(["run", "--foreground", "--allow-missing-config"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn isolated daemon")
    }

    let dir = temp_dir("stream");
    let rt = dir.join("rt");
    let mut daemon = Daemon {
        child: start(&dir),
        dir,
    };
    assert!(wait_for_hello(&rt, &mut daemon.child));

    let endpoint = engine_endpoint(&rt);
    let discover = || {
        voxid::engine::send_ipc_request(
            &endpoint,
            &IpcRequest::Hello {
                protocol_version: STREAM_HELLO_PROTOCOL_VERSION,
            },
        )
        .unwrap()
    };
    let response = discover();
    let IpcResponse::StreamHello { ref name, epoch } = response else {
        panic!("expected a stream mapping, got {response:?}");
    };
    #[cfg(unix)]
    let _cleanup = CleanupNamedMapping(name);
    let mapped = StreamRegion::open(name, epoch).unwrap();
    assert_eq!(mapped.epoch(), epoch);
    assert!(
        mapped
            .stream(0)
            .unwrap()
            .header
            .idle
            .load(std::sync::atomic::Ordering::Acquire)
    );
    assert_eq!(discover(), response);

    // The table follows the deck inputs of the running configuration.
    assert_eq!(mapped.input_id(0), Some(String::new()));
    let mut cfg = voxid::config::VoxidConfig::default();
    let mut input = voxid::config::InputDevice::new("bgm", "BGM");
    input.source_kind = voxid::config::InputSourceKind::BgmDeck;
    cfg.inputs.push(input);
    let request = IpcRequest::CommitConfig {
        config: Box::new(cfg),
    };
    let committed = voxid::engine::send_ipc_request(&endpoint, &request).unwrap();
    assert!(
        !matches!(committed, IpcResponse::Error { .. }),
        "{committed:?}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while mapped.input_id(0).as_deref() != Some("bgm") {
        assert!(
            std::time::Instant::now() < deadline,
            "the table never changes"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(wait_for_hello(&rt, &mut daemon.child));

    daemon.child.kill().unwrap();
    daemon.child.wait().unwrap();
    daemon.child = start(&daemon.dir);
    assert!(wait_for_hello(&rt, &mut daemon.child));
    let IpcResponse::StreamHello {
        name: new_name,
        epoch: new_epoch,
    } = discover()
    else {
        panic!("expected a mapping from the replacement daemon");
    };
    assert_ne!(&new_name, name);
    assert_ne!(new_epoch, epoch);
    assert!(StreamRegion::open(&new_name, epoch).is_err());

    let replacement = StreamRegion::open(&new_name, new_epoch).unwrap();
    let old_stream = mapped.stream(0).unwrap();
    old_stream.store_frame(0, 0, [0.25, -0.5]);
    assert_eq!(replacement.stream(0).unwrap().load_frame(0, 0), [0.0; 2]);
    #[cfg(unix)]
    assert!(
        StreamRegion::open(name, epoch).is_err(),
        "replacement left the old name published"
    );
    drop(mapped);
    drop(replacement);
    let _ = voxid::engine::send_ipc_request(&endpoint, &IpcRequest::Shutdown);
    wait_exit(&mut daemon.child);
    assert!(
        StreamRegion::open(&new_name, new_epoch).is_err(),
        "daemon left its mapping behind"
    );
}
