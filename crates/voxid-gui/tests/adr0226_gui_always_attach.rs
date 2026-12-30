//! Tests for root ADR 0226: `voxid-gui` always attaches to the resident daemon
//! and never embeds the audio engine. Runs on Unix and Windows (section 12).
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use voxid::config::VoxidConfig;
use voxid::driver::{Compatibility, MicrophonePermission, PreflightReport, SystemAudioPermission};
use voxid::engine::{
    AudioEngineRuntime, EngineError, IPC_PROTOCOL_VERSION, IpcRequest, IpcResponse, IpcServer,
    RuntimeLock, RuntimeMode, engine_endpoint, negotiate_hello_response,
};
use voxid::fs as vfs;
use voxid::ui_state::{AudioEngineStatus, IoClockMode};
use voxid_gui::app::startup_failure_lifecycle;
use voxid_gui::bridge::{GuiEngineBridge, daemon_autostart_args};
use voxid_gui::degraded::{DegradedDiagnosisInput, DegradedReason, diagnose_degraded_status};
use voxid_gui::tray::DaemonLifecycleState;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Short temporary directory so `engine.sock` stays within `sun_path` on Unix.
fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let base = if cfg!(unix) {
        PathBuf::from("/tmp")
    } else {
        std::env::temp_dir()
    };
    let dir = base.join(format!("vx226-{label}-{}-{n}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn no_spawn(_cfg: &Path, _rt: &Path, _config_exists: bool) -> Result<(), EngineError> {
    panic!("a running daemon must be attached without auto-start");
}

/// Mock daemon that holds `engine.lock` and answers on the engine endpoint
/// with `protocol_version` (same shape as `adr0162_attached_lifecycle.rs`).
fn spawn_mock_daemon(
    rt_dir: &Path,
    protocol_version: u32,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let lock = RuntimeLock::acquire(rt_dir).expect("acquire lock");
    serve_mock_daemon(lock, rt_dir, protocol_version)
}

/// Binds the engine endpoint and answers on it while holding `lock`.
fn serve_mock_daemon(
    lock: RuntimeLock,
    rt_dir: &Path,
    protocol_version: u32,
) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let server = IpcServer::bind(engine_endpoint(rt_dir)).expect("bind endpoint");
    let runtime =
        AudioEngineRuntime::new_in_process(VoxidConfig::default(), RuntimeMode::HeadlessDaemon)
            .unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        let _keep_lock = lock;
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| match req {
                IpcRequest::Hello { .. } if protocol_version != IPC_PROTOCOL_VERSION => {
                    IpcResponse::Hello {
                        protocol_version,
                        engine_version: "9.9.9".to_string(),
                        shm_protocol_version: voxid::driver::SHM_PROTOCOL_VERSION,
                        telemetry_shm_name: None,
                        config_revision: 0,
                    }
                }
                IpcRequest::Hello { protocol_version } => {
                    negotiate_hello_response(protocol_version, None, runtime.config_revision())
                }
                IpcRequest::Status => IpcResponse::Status(runtime.status()),
                IpcRequest::GetConfig => IpcResponse::Config(runtime.config().clone()),
                _ => IpcResponse::Ok,
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    (stop, handle)
}

/// Lines of `crates/voxid-gui/src` outside tests, with their file paths.
fn non_test_gui_source_lines() -> Vec<(PathBuf, String)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                if name != "tests" {
                    walk(&path, out);
                }
            } else if name.ends_with(".rs") && name != "tests.rs" {
                let text = fs::read_to_string(&path).unwrap();
                out.extend(text.lines().map(|l| (path.clone(), l.to_string())));
            }
        }
    }
    let mut out = Vec::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
    out
}

/// Every text file under `crates/`, skipping build output.
fn crate_files() -> Vec<(PathBuf, String)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                if name != "target" && !name.starts_with('.') {
                    walk(&path, out);
                }
            } else if let Ok(text) = fs::read_to_string(&path) {
                out.push((path, text));
            }
        }
    }
    let mut out = Vec::new();
    walk(
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap(),
        &mut out,
    );
    out
}

#[test]
fn adr0226_i1_i2_i3_i4_no_embedded_runtime_in_gui() {
    let lines = non_test_gui_source_lines();

    // I1: no `IpcRequest` match arm in the non-test GUI sources.
    let arms: Vec<_> = lines
        .iter()
        .filter(|(_, l)| {
            let t = l.trim_start();
            let t = t.strip_prefix('|').map_or(t, str::trim_start);
            t.strip_prefix("IpcRequest::")
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
        })
        .collect();
    assert!(arms.is_empty(), "I1: IpcRequest arms in GUI: {arms:?}");

    // I2: no lock, endpoint, or in-process runtime outside the wasm32 one.
    let engine_owning: Vec<_> = lines
        .iter()
        .filter(|(_, l)| {
            ["RuntimeLock::acquire", "IpcServer::bind", "new_in_process"]
                .iter()
                .any(|needle| l.contains(needle))
        })
        .collect();
    assert_eq!(
        engine_owning.len(),
        1,
        "I2: only the wasm32 runtime may be created: {engine_owning:?}"
    );
    assert!(engine_owning[0].1.contains("RuntimeMode::WasmInProcess"));

    // I3 and I4: removed names. Needles are split so this file does not match itself.
    let i3_needles = [
        concat!("handle_", "embedded_ipc"),
        concat!("prepare_", "embedded_inner"),
        concat!("PreparedUnix", "EmbeddedBridge"),
        concat!("PreparedWindows", "Bridge"),
        concat!("DaemonAttach", "Policy"),
        concat!("allow_embedded", "_fallback"),
        concat!("windows_io", "_driver"),
        concat!("windows_shm", "_arena"),
    ];
    let i4_needle = concat!("Embedded", "InGui");
    let gui_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut i3_hits = Vec::new();
    let mut i4_hits = Vec::new();
    for (path, text) in crate_files() {
        if path.starts_with(gui_dir) && i3_needles.iter().any(|n| text.contains(n)) {
            i3_hits.push(path.clone());
        }
        if text.contains(i4_needle) {
            i4_hits.push(path);
        }
    }
    assert!(
        i3_hits.is_empty(),
        "I3: removed GUI names remain: {i3_hits:?}"
    );
    assert!(
        i4_hits.is_empty(),
        "I4: removed runtime mode remains: {i4_hits:?}"
    );
}

#[test]
fn adr0226_i5_attached_on_success() {
    let dir = temp_dir("i5");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &VoxidConfig::default()).unwrap();
    let (stop, handle) = spawn_mock_daemon(&rt_dir, IPC_PROTOCOL_VERSION);

    let mut bridge =
        GuiEngineBridge::startup_with_spawner(cfg_path, rt_dir, Duration::from_secs(2), no_spawn)
            .expect("attach to the running daemon");
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
    bridge.shutdown().unwrap();

    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0226_i6_no_runtime_on_failure() {
    let dir = temp_dir("i6");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &VoxidConfig::default()).unwrap();

    // Auto-start fails: startup errors and the GUI never takes the lock or the endpoint.
    let rt_fail = dir.join("rt-fail");
    let err = GuiEngineBridge::startup_with_spawner(
        cfg_path.clone(),
        rt_fail.clone(),
        Duration::from_millis(100),
        |_, _, _| Err(EngineError::Ipc("spawn disabled".to_string())),
    )
    .err()
    .expect("startup must fail when auto-start fails");
    assert!(matches!(err, EngineError::Ipc(_)), "got {err:?}");
    assert!(!voxid::engine::is_runtime_lock_held(&rt_fail));
    assert!(!voxid::engine::lock_file_path(&rt_fail).exists());

    // Auto-started child never answers: `NotRunning` after the wait.
    let rt_silent = dir.join("rt-silent");
    let err = GuiEngineBridge::startup_with_spawner(
        cfg_path,
        rt_silent.clone(),
        Duration::from_millis(100),
        |_, _, _| Ok(()),
    )
    .err()
    .expect("startup must fail when the daemon never answers");
    assert!(matches!(err, EngineError::NotRunning), "got {err:?}");
    assert!(!voxid::engine::is_runtime_lock_held(&rt_silent));

    let _ = fs::remove_dir_all(&dir);
}

/// Accepts connections on the endpoint, hands each one to `answer`, and counts them until `stop`.
#[cfg(unix)]
fn spawn_raw_endpoint(
    rt_dir: &Path,
    stop: &Arc<AtomicBool>,
    answer: fn(std::os::unix::net::UnixStream),
) -> std::thread::JoinHandle<usize> {
    let listener =
        std::os::unix::net::UnixListener::bind(voxid::engine::socket_file_path(rt_dir)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let stop = Arc::clone(stop);
    std::thread::spawn(move || {
        let mut accepted = 0;
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    accepted += 1;
                    answer(stream);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        accepted
    })
}

/// A daemon that drops the first connection and answers later is attached within the wait.
#[cfg(unix)]
#[test]
fn adr0226_i5_hello_is_retried_after_a_dropped_connection() {
    let dir = temp_dir("i5r");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &VoxidConfig::default()).unwrap();
    let lock = RuntimeLock::acquire(&rt_dir).unwrap();
    let listener =
        std::os::unix::net::UnixListener::bind(voxid::engine::socket_file_path(&rt_dir)).unwrap();
    let daemon_rt = rt_dir.clone();
    let daemon = std::thread::spawn(move || {
        drop(listener.accept().unwrap());
        drop(listener);
        let _ = fs::remove_file(voxid::engine::socket_file_path(&daemon_rt));
        serve_mock_daemon(lock, &daemon_rt, IPC_PROTOCOL_VERSION)
    });

    let bridge =
        GuiEngineBridge::startup_with_spawner(cfg_path, rt_dir, Duration::from_secs(20), no_spawn);
    let (stop, handle) = daemon.join().unwrap();
    let attached = bridge.map(|mut bridge| {
        let mode = bridge.mode();
        bridge.shutdown().unwrap();
        mode
    });
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(attached.expect("attach"), RuntimeMode::AttachedClient);
}

/// A daemon that never answers ends the wait as `AlreadyRunning`; an invalid answer ends it at once.
#[cfg(unix)]
#[test]
fn adr0226_i6_unanswered_hello_waits_and_invalid_answer_does_not() {
    use std::io::{Read, Write};

    let dir = temp_dir("i6r");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &VoxidConfig::default()).unwrap();
    let start = |label: &str, wait: Duration, answer: fn(std::os::unix::net::UnixStream)| {
        let rt_dir = dir.join(label);
        let _lock = RuntimeLock::acquire(&rt_dir).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let endpoint = spawn_raw_endpoint(&rt_dir, &stop, answer);
        let err = GuiEngineBridge::startup_with_spawner(cfg_path.clone(), rt_dir, wait, no_spawn)
            .err()
            .expect("startup must fail");
        stop.store(true, Ordering::Relaxed);
        (err, endpoint.join().unwrap())
    };

    let (err, accepted) = start("drop", Duration::from_millis(200), drop);
    assert!(matches!(err, EngineError::AlreadyRunning), "got {err:?}");
    assert!(accepted > 1, "Hello must be sent again");

    let (err, accepted) = start("junk", Duration::from_secs(20), |mut stream| {
        let mut request = [0_u8; 16];
        let _ = stream.set_nonblocking(false);
        let _ = stream.read(&mut request);
        let _ = stream.write_all(&[0xFF; 64]);
    });
    assert!(matches!(err, EngineError::Ipc(_)), "got {err:?}");
    assert_eq!(accepted, 1, "an invalid answer must not be retried");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0226_i7_allow_missing_config_passed_only_when_absent() {
    let dir = temp_dir("i7");
    let present = dir.join("present").join("config.toml");
    vfs::save_config(&present, &VoxidConfig::default()).unwrap();
    let missing = dir.join("missing").join("config.toml");

    for (cfg_path, expected_exists) in [(present, true), (missing.clone(), false)] {
        let seen: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_cb = Arc::clone(&seen);
        let rt_dir = dir.join(format!("rt-{expected_exists}"));
        let _ = GuiEngineBridge::startup_with_spawner(
            cfg_path.clone(),
            rt_dir,
            Duration::from_millis(50),
            move |_, _, config_exists| {
                seen_cb.lock().unwrap().push(config_exists);
                Ok(())
            },
        );
        assert_eq!(*seen.lock().unwrap(), vec![expected_exists]);

        let args = daemon_autostart_args(&cfg_path, expected_exists);
        let has_flag = args.iter().any(|a| a == "--allow-missing-config");
        assert_eq!(has_flag, !expected_exists, "args: {args:?}");
        assert_eq!(
            args[..4],
            [
                std::ffi::OsString::from("--config"),
                cfg_path.clone().into_os_string(),
                "run".into(),
                "--foreground".into(),
            ]
        );
    }
    assert!(!missing.exists(), "startup must never create config.toml");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0226_i9_startup_failure_lifecycle_and_reason() {
    let dir = temp_dir("i9");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &VoxidConfig::default()).unwrap();

    // ProtocolMismatch from a real startup against a daemon of another version.
    let rt_mm = dir.join("rt-mm");
    let (stop, handle) = spawn_mock_daemon(&rt_mm, IPC_PROTOCOL_VERSION + 99);
    let mismatch = GuiEngineBridge::startup_with_spawner(
        cfg_path.clone(),
        rt_mm,
        Duration::from_millis(200),
        no_spawn,
    )
    .err()
    .expect("protocol mismatch must fail startup");
    stop.store(true, Ordering::Relaxed);
    handle.join().unwrap();
    assert!(matches!(mismatch, EngineError::ProtocolMismatch { .. }));

    // AlreadyRunning: the lock is held but nothing answers.
    let rt_held = dir.join("rt-held");
    let _lock = RuntimeLock::acquire(&rt_held).unwrap();
    let already = GuiEngineBridge::startup_with_spawner(
        cfg_path,
        rt_held,
        Duration::from_millis(100),
        no_spawn,
    )
    .err()
    .expect("held lock without a daemon must fail startup");
    assert!(matches!(already, EngineError::AlreadyRunning));

    let status = AudioEngineStatus {
        running: false,
        sample_rate_hz: 48_000,
        block_size_frames: 256,
        estimated_latency_ms: 5.33,
        latency_metrics: Default::default(),
        clock_mode: IoClockMode::default(),
        howling_mode: Default::default(),
        howling_tripped: false,
        current_attenuation_db: 0.0,
        recording_active: false,
        recording_elapsed_ms: 0,
        recording_dropped_frames: 0,
        recording_output_path: None,
        recording_start_path: None,
        recording_error: None,
        config_revision: 0,
    };
    let preflight = PreflightReport {
        compatibility: Compatibility::Compatible,
        microphone: MicrophonePermission::Authorized,
        system_audio: SystemAudioPermission::Authorized,
        warnings: Vec::new(),
        virtual_routing_ready: true,
    };
    let reasons = |lifecycle: &DaemonLifecycleState| {
        diagnose_degraded_status(&DegradedDiagnosisInput {
            runtime_mode: Some(RuntimeMode::AttachedClient),
            audio_status: &status,
            planned_clock_mode: IoClockMode::OutputCallbackDirect,
            configured_buffer_frames: 256,
            is_degraded: false,
            has_io_driver: false,
            io_diagnostics: None,
            io_diagnostics_unavailable_over_ipc: false,
            daemon_lifecycle: lifecycle,
            preflight: &preflight,
            last_error: None,
            secrets: &[],
            io_driver_restarting: false,
            buffer_switch_in_progress: false,
            driver_operation_in_progress: false,
            os_settings_supported: true,
        })
        .reasons
        .into_iter()
        .map(|r| r.reason)
        .collect::<Vec<_>>()
    };

    let mm_lifecycle = startup_failure_lifecycle(&mismatch);
    assert_eq!(
        mm_lifecycle,
        DaemonLifecycleState::Error {
            message: mismatch.to_string()
        }
    );
    let mm_reasons = reasons(&mm_lifecycle);
    assert!(
        mm_reasons
            .iter()
            .any(|r| matches!(r, DegradedReason::ProtocolMismatch { .. })),
        "{mm_reasons:?}"
    );
    assert!(!mm_reasons.contains(&DegradedReason::DaemonDisconnected));

    for err in [already, EngineError::NotRunning] {
        let lifecycle = startup_failure_lifecycle(&err);
        assert_eq!(lifecycle, DaemonLifecycleState::Disconnected, "{err:?}");
        assert!(
            reasons(&lifecycle).contains(&DegradedReason::DaemonDisconnected),
            "{err:?}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}
