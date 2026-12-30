#![cfg(all(unix, not(target_arch = "wasm32")))]

//! Integration tests for ADR 0180 in `voxid-gui`:
//! `AttachedClient` `set_buffer_frames` IPC behavior (`I4`, `I5`, `A3`) and
//! top-bar latency breakdown formatting from daemon `IpcRequest::Status` (`I6`, `A4`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, OutputTargetKind, VoxidConfig};
use voxid::engine::{
    AudioEngineRuntime, EngineError, IpcRequest, IpcResponse, IpcServer, RuntimeLock, RuntimeMode,
    commit_config_on_runtime, negotiate_hello_response, socket_file_path,
};
use voxid::fs as vfs;
use voxid::ui_state::{AudioEngineStatus, DeviceLatencyMetrics, IoClockMode};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::GuiEngineBridge;
use voxid_gui::cpu_usage::{
    format_audio_status_details, format_audio_status_label, format_compact_audio_status_label,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir =
        PathBuf::from("/tmp").join(format!("vx180g-{label}-{}-{n}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_physical_output_config(buffer_frames: u32) -> VoxidConfig {
    let mut cfg = VoxidConfig {
        monitor_device: Some("System Default".to_string()),
        ..Default::default()
    };
    cfg.audio.buffer_frames = buffer_frames;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    let mut out = OutputDevice::new("out-2", "Main Physical");
    out.target_kind = OutputTargetKind::PhysicalDevice;
    out.monitor = true;
    cfg.outputs.push(out);
    cfg
}

struct MockDaemon {
    runtime: Arc<Mutex<AudioEngineRuntime>>,
    stop: Arc<AtomicBool>,
    reject_commit: Arc<AtomicBool>,
    commit_count: Arc<AtomicUsize>,
    last_committed_frames: Arc<AtomicUsize>,
    status_override: Arc<Mutex<Option<AudioEngineStatus>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockDaemon {
    fn spawn(rt_dir: &Path, cfg: VoxidConfig) -> Self {
        let _lock = RuntimeLock::acquire(rt_dir).expect("acquire lock");
        let sock_path = socket_file_path(rt_dir);
        let server = IpcServer::bind(&sock_path).expect("bind server");
        let runtime = Arc::new(Mutex::new(
            AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap(),
        ));
        let rt_srv = Arc::clone(&runtime);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let reject_commit = Arc::new(AtomicBool::new(false));
        let reject_srv = Arc::clone(&reject_commit);
        let commit_count = Arc::new(AtomicUsize::new(0));
        let commit_count_srv = Arc::clone(&commit_count);
        let last_committed_frames = Arc::new(AtomicUsize::new(0));
        let last_frames_srv = Arc::clone(&last_committed_frames);
        let status_override = Arc::new(Mutex::new(None::<AudioEngineStatus>));
        let status_srv = Arc::clone(&status_override);

        let handle = std::thread::spawn(move || {
            let _keep_lock = _lock;
            while !stop_srv.load(Ordering::Relaxed) {
                let _ = server.poll(|req| {
                    let mut rt = rt_srv.lock().unwrap();
                    match req {
                        IpcRequest::Hello { protocol_version } => {
                            negotiate_hello_response(protocol_version, None, rt.config_revision())
                        }
                        IpcRequest::Status => {
                            if let Some(status) = status_srv.lock().unwrap().clone() {
                                IpcResponse::Status(status)
                            } else {
                                let mut status = rt.status();
                                // Model a healthy physical-output daemon merged with an active driver (ADR 0192 I6).
                                status.clock_mode = IoClockMode::OutputCallbackDirect;
                                IpcResponse::Status(status)
                            }
                        }
                        IpcRequest::GetConfig => IpcResponse::Config(rt.config().clone()),
                        IpcRequest::CommitConfig { config } => {
                            commit_count_srv.fetch_add(1, Ordering::SeqCst);
                            last_frames_srv
                                .store(config.audio.buffer_frames as usize, Ordering::SeqCst);
                            if reject_srv.load(Ordering::SeqCst) {
                                return IpcResponse::Error {
                                    code: "commit_rejected".to_string(),
                                    message: "buffer switch rejected by mock daemon".to_string(),
                                };
                            }
                            match commit_config_on_runtime(&mut rt, *config, None) {
                                Ok(_) => IpcResponse::Config(rt.config().clone()),
                                Err(err) => IpcResponse::Error {
                                    code: "commit_failed".to_string(),
                                    message: err.to_string(),
                                },
                            }
                        }
                        _ => IpcResponse::Ok,
                    }
                });
                std::thread::sleep(Duration::from_millis(5));
            }
        });

        Self {
            runtime,
            stop,
            reject_commit,
            commit_count,
            last_committed_frames,
            status_override,
            handle: Some(handle),
        }
    }
}

impl Drop for MockDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn attach_bridge(cfg_path: &Path, rt_dir: &Path) -> GuiEngineBridge {
    let bridge = GuiEngineBridge::startup_with_spawner(
        cfg_path.to_path_buf(),
        rt_dir.to_path_buf(),
        Duration::from_secs(1),
        |_, _, _| Err(EngineError::Ipc("should not spawn".to_string())),
    )
    .expect("attach to mock daemon");
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
    bridge
}

#[gpui::test]
fn adr0180_i4_i5_a3_attached_set_buffer_frames_sends_commit_and_keeps_io_driver_none(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("attached-switch");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let cfg = sample_physical_output_config(512);
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let daemon = MockDaemon::spawn(&rt_dir, cfg.clone());
    let mut attached = attach_bridge(&cfg_path, &rt_dir);

    assert!(!attached.has_io_driver());
    assert!(!attached.is_audio_degraded());
    let initial_rev = daemon.runtime.lock().unwrap().config_revision();

    // Success case: CommitConfig sent, no idle io_driver installed, revision synced, config saved.
    attached
        .set_buffer_frames(256)
        .expect("set_buffer_frames(256) should succeed");
    attached.finish_background_commit_for_test().unwrap();
    assert_eq!(
        daemon.runtime.lock().unwrap().status().block_size_frames,
        256
    );
    assert_eq!(daemon.commit_count.load(Ordering::SeqCst), 1);
    assert_eq!(daemon.last_committed_frames.load(Ordering::SeqCst), 256);
    assert!(!attached.has_io_driver());
    assert!(!attached.is_audio_degraded());
    assert_eq!(attached.config().audio.buffer_frames, 256);
    assert_eq!(
        attached.config_revision(),
        daemon.runtime.lock().unwrap().config_revision()
    );
    assert!(attached.config_revision() > initial_rev);
    let saved_ok = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(saved_ok.audio.buffer_frames, 256);

    // Failure case: CommitConfig rejected, local config/revision/config.toml stay unchanged.
    let rev_before_reject = attached.config_revision();
    daemon.reject_commit.store(true, Ordering::SeqCst);
    attached
        .set_buffer_frames(128)
        .expect("the daemon answers later (root ADR 0278)");
    let err = attached
        .finish_background_commit_for_test()
        .expect_err("rejected CommitConfig must return Err");
    assert!(err.to_string().contains("rejected"));
    assert_eq!(daemon.commit_count.load(Ordering::SeqCst), 2);
    assert_eq!(daemon.last_committed_frames.load(Ordering::SeqCst), 128);
    assert!(!attached.has_io_driver());
    assert!(!attached.is_audio_degraded());
    assert_eq!(attached.config().audio.buffer_frames, 256);
    assert_eq!(attached.config_revision(), rev_before_reject);
    let saved_after_reject = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(saved_after_reject.audio.buffer_frames, 256);

    // Verify VoxidApp::apply_buffer_frames surfaces the daemon rejection in `last_error`.
    let app_dir = temp_dir("app-reject");
    let app_cfg_path = app_dir.join("config.toml");
    let app_rt_dir = app_dir.join("rt");
    vfs::save_config(&app_cfg_path, &saved_after_reject).unwrap();
    let window = cx.open_window(size(px(1280.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, app_cfg_path, app_rt_dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, _cx| {
            let slot = app.bridge_mut_for_test().expect("bridge slot");
            *slot = attached;
            app.apply_buffer_frames(128);
            app.finish_loading_audio_for_test();
            let err_msg = app
                .last_error
                .as_deref()
                .expect("apply_buffer_frames must store daemon error in last_error");
            assert!(err_msg.contains("rejected"), "unexpected error: {err_msg}");
            let bridge = app.bridge_for_test().expect("bridge");
            assert!(!bridge.has_io_driver());
            assert!(!bridge.is_audio_degraded());
            assert_eq!(bridge.config().audio.buffer_frames, 256);
        })
        .unwrap();

    let saved_after_app = vfs::load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(saved_after_app.audio.buffer_frames, 256);
}

#[test]
fn adr0180_i6_a4_attached_status_formats_latency_breakdown_in_top_bar() {
    let dir = temp_dir("status-breakdown");
    let rt_dir = dir.join("rt");
    let cfg_path = dir.join("config.toml");
    let cfg = sample_physical_output_config(256);
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let daemon = MockDaemon::spawn(&rt_dir, cfg);
    let metrics = DeviceLatencyMetrics {
        actual_buffer_frames: 256,
        device_latency_frames: 48,
        safety_offset_frames: 16,
        graph_latency_frames: 128,
        input_device_latency_frames: 32,
        asrc_buffer_frames: 128,
    };
    *daemon.status_override.lock().unwrap() = Some(AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: 256,
        estimated_latency_ms: metrics.total_latency_ms(48_000),
        latency_metrics: metrics,
        clock_mode: IoClockMode::OutputCallbackDirect,
        howling_mode: voxid::config::HowlingProtectionMode::default(),
        howling_tripped: false,
        current_attenuation_db: 0.0,
        recording_active: false,
        recording_elapsed_ms: 0,
        recording_dropped_frames: 0,
        recording_output_path: None,
        recording_start_path: None,
        recording_error: None,
        config_revision: 7,
    });

    let attached = attach_bridge(&cfg_path, &rt_dir);
    let status = attached.status();
    assert_eq!(status.clock_mode, IoClockMode::OutputCallbackDirect);
    assert_eq!(status.latency_metrics, metrics);
    assert_eq!(status.block_size_frames, 256);
    assert!((status.estimated_latency_ms - metrics.total_latency_ms(48_000)).abs() < 1e-3);

    let compact = format_compact_audio_status_label("ACTIVE", &status, Some(1.3));
    assert_eq!(
        compact,
        "ACTIVE | 48 kHz | Est. latency 12.7 ms | CPU: 1.3%"
    );
    for abbr in ["buf:", "dev:", "safe:", "graph:", "in_dev:", "asrc:"] {
        assert!(!compact.contains(abbr), "compact label must omit {abbr}");
    }
    let formatted = format_audio_status_label("ACTIVE", &status, Some(1.3));
    assert_eq!(formatted, compact);
    let details = format_audio_status_details(&status);
    assert!(details.contains("Output buffer: 256 frames (5.3 ms)"));
    assert!(details.contains("Output device: 48 frames (1.0 ms)"));
    assert!(details.contains("Safety offset: 16 frames (0.3 ms)"));
    assert!(details.contains("Graph: 128 frames (2.7 ms)"));
    assert!(details.contains("Input device: 32 frames (0.7 ms)"));
    assert!(details.contains("ASRC buffer target: 128 frames (2.7 ms)"));
}
