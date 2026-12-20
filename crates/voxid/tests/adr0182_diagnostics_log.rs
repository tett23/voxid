#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::mem::{align_of, size_of};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use voxid::backend::SharedRingHeader;
use voxid::capture::{AsrcConfig, CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    DEFAULT_LOG_MAX_FILE_BYTES, DEFAULT_LOG_MAX_FILES, DEFAULT_LOG_METRICS_INTERVAL_MS,
    LocalBridgeConfig, LoggingConfig, MAX_LOG_MAX_FILE_BYTES, MAX_LOG_MAX_FILES,
    MAX_LOG_METRICS_INTERVAL_MS, MIN_LOG_MAX_FILE_BYTES, MIN_LOG_MAX_FILES,
    MIN_LOG_METRICS_INTERVAL_MS, ObsWebSocketConfig, ValidationError, VoxidConfig,
};
use voxid::diagnostics::{
    CaptureDiagnosticCounters, DAEMON_BOOTSTRAP_LOG_FILENAME, DAEMON_LOG_FILENAME, DaemonLogPaths,
    DiagLogLevel, DiagnosticLogWriter, DiagnosticMetricsTracker, IoDiagnosticSnapshot,
    IoRecoveryTrigger, LogOpenOs, LogOpenTarget, LogRotationPolicy, collect_config_secrets,
    format_utc_iso8601_ms, plan_open_logs_command, redact_log_message,
    resolve_daemon_log_paths_for_platform, select_log_open_target,
};
use voxid::driver::Platform;
use voxid::engine::{AudioGraph, DEFAULT_COMMAND_QUEUE_CAPACITY, EngineCommandQueue};
use voxid::io::{IoClockMode, IoStallMonitor};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::WaveformRing;

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(label: &str) -> PathBuf {
    let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0182-{label}-{}-{seq}-{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn adr0182_i1_a1_log_dir_resolution_precedence_and_platform_defaults() {
    // Explicit env overrides config and platform default.
    let env_win = resolve_daemon_log_paths_for_platform(
        Platform::MacOs,
        Some("/custom/logs"),
        Some("/cfg/logs"),
        Some("/Users/u"),
        None,
        None,
        None,
    )
    .expect("env override");
    assert_eq!(env_win.dir, PathBuf::from("/custom/logs"));
    assert_eq!(env_win.main_log, PathBuf::from("/custom/logs/daemon.log"));
    assert_eq!(
        env_win.bootstrap_log,
        PathBuf::from("/custom/logs/daemon-bootstrap.log")
    );

    // Blank env and whitespace-only config fall through to macOS default.
    let mac = resolve_daemon_log_paths_for_platform(
        Platform::MacOs,
        Some(""),
        Some("   \t  "),
        Some("/Users/u"),
        None,
        None,
        None,
    )
    .expect("macOS default");
    assert_eq!(mac.dir, PathBuf::from("/Users/u/Library/Logs/voxid"));

    // Config overrides platform default when env is unset or blank.
    let cfg_win = resolve_daemon_log_paths_for_platform(
        Platform::MacOs,
        Some("   "),
        Some("/cfg/logs"),
        Some("/Users/u"),
        None,
        None,
        None,
    )
    .expect("config override");
    assert_eq!(cfg_win.dir, PathBuf::from("/cfg/logs"));

    // Linux prefers XDG_STATE_HOME, otherwise ~/.local/state/voxid.
    let linux_xdg = resolve_daemon_log_paths_for_platform(
        Platform::Linux,
        None,
        None,
        Some("/home/u"),
        Some("/state"),
        None,
        None,
    )
    .expect("linux xdg default");
    assert_eq!(linux_xdg.dir, PathBuf::from("/state/voxid"));

    let linux_home = resolve_daemon_log_paths_for_platform(
        Platform::Linux,
        None,
        Some(""),
        Some("/home/u"),
        Some("  "),
        None,
        None,
    )
    .expect("linux home default");
    assert_eq!(linux_home.dir, PathBuf::from("/home/u/.local/state/voxid"));

    // Windows prefers LOCALAPPDATA, otherwise USERPROFILE\AppData\Local.
    let win_local = resolve_daemon_log_paths_for_platform(
        Platform::Windows,
        None,
        None,
        None,
        None,
        Some("C:/Users/u/AppData/Local"),
        Some("C:/Users/u"),
    )
    .expect("windows LOCALAPPDATA default");
    assert_eq!(
        win_local.dir,
        PathBuf::from("C:/Users/u/AppData/Local")
            .join("voxid")
            .join("logs")
    );

    let win_profile = resolve_daemon_log_paths_for_platform(
        Platform::Windows,
        None,
        None,
        None,
        None,
        Some(""),
        Some("C:/Users/u"),
    )
    .expect("windows USERPROFILE default");
    assert_eq!(
        win_profile.dir,
        PathBuf::from("C:/Users/u")
            .join("AppData")
            .join("Local")
            .join("voxid")
            .join("logs")
    );

    // No usable inputs returns None.
    assert!(
        resolve_daemon_log_paths_for_platform(
            Platform::Linux,
            Some("  "),
            Some(""),
            None,
            None,
            None,
            None,
        )
        .is_none()
    );
}

#[cfg(unix)]
#[test]
fn adr0182_i2_a1_log_dir_and_file_permissions_unix() {
    use std::os::unix::fs::PermissionsExt;

    let dir = unique_temp_dir("perms");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();

    let paths = DaemonLogPaths::from_dir(dir.clone());
    let policy = LogRotationPolicy {
        max_file_bytes: 180,
        max_files: 3,
    };
    let mut writer = DiagnosticLogWriter::open(paths.clone(), policy, Vec::new(), false).unwrap();
    let dir_mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);
    let main_mode = fs::metadata(&paths.main_log).unwrap().permissions().mode() & 0o777;
    assert_eq!(main_mode, 0o600);

    // Trigger rotation and ensure the newly created daemon.log is still 0o600.
    let payload = "x".repeat(120);
    writer
        .write_record(DiagLogLevel::Info, "test", &payload)
        .unwrap();
    writer
        .write_record(DiagLogLevel::Info, "test", &payload)
        .unwrap();
    let rotated_main_mode = fs::metadata(&paths.main_log).unwrap().permissions().mode() & 0o777;
    assert_eq!(rotated_main_mode, 0o600);
    assert!(dir.join(format!("{DAEMON_LOG_FILENAME}.1")).exists());

    // Ensure bootstrap log creation also enforces 0o600 even if pre-existing file was 0o644.
    fs::write(&paths.bootstrap_log, b"init\n").unwrap();
    fs::set_permissions(&paths.bootstrap_log, fs::Permissions::from_mode(0o644)).unwrap();
    let _bf = voxid::diagnostics::open_private_append_file(&paths.bootstrap_log).unwrap();
    let boot_mode = fs::metadata(&paths.bootstrap_log)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(boot_mode, 0o600);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0182_i5_a4_log_rotation_bounds_and_single_oversized_line() {
    // 1) Normal multi-generation rotation bounded by max_files and max_file_bytes.
    let dir = unique_temp_dir("rot-bounds");
    let paths = DaemonLogPaths::from_dir(dir.clone());
    let policy = LogRotationPolicy {
        max_file_bytes: 200,
        max_files: 3,
    };
    let mut writer = DiagnosticLogWriter::open(paths.clone(), policy, Vec::new(), false).unwrap();
    let msg = "a".repeat(80); // ~118 bytes with timestamp/level/component
    writer
        .write_record(DiagLogLevel::Info, "core", &msg)
        .unwrap();
    assert!(paths.main_log.exists());
    assert!(!dir.join("daemon.log.1").exists());
    let first_len = fs::metadata(&paths.main_log).unwrap().len();
    assert!(first_len <= 200);

    writer
        .write_record(DiagLogLevel::Info, "core", &msg)
        .unwrap();
    assert!(dir.join("daemon.log.1").exists());
    assert!(!dir.join("daemon.log.2").exists());

    for _ in 0..5 {
        writer
            .write_record(DiagLogLevel::Info, "core", &msg)
            .unwrap();
    }
    let log_files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(DAEMON_LOG_FILENAME)
        })
        .collect();
    assert!(
        log_files.len() <= 3,
        "expected <= 3 files, got {}",
        log_files.len()
    );
    for entry in log_files {
        let len = entry.metadata().unwrap().len();
        assert!(
            len <= 200,
            "{} exceeded 200 bytes: {len}",
            entry.path().display()
        );
    }
    let _ = fs::remove_dir_all(&dir);

    // 2) Single oversized line into an empty daemon.log is written once without infinite rotation.
    let dir2 = unique_temp_dir("rot-oversized");
    let paths2 = DaemonLogPaths::from_dir(dir2.clone());
    let mut writer2 = DiagnosticLogWriter::open(
        paths2.clone(),
        LogRotationPolicy {
            max_file_bytes: 64,
            max_files: 3,
        },
        Vec::new(),
        false,
    )
    .unwrap();
    writer2
        .write_record(DiagLogLevel::Warn, "core", &"Z".repeat(120))
        .unwrap();
    assert!(!dir2.join("daemon.log.1").exists());
    assert!(fs::metadata(&paths2.main_log).unwrap().len() > 100);
    // Next write rotates the oversized line into .1.
    writer2
        .write_record(DiagLogLevel::Info, "core", "after")
        .unwrap();
    assert!(dir2.join("daemon.log.1").exists());
    let _ = fs::remove_dir_all(&dir2);

    // 3) max_files == 1 truncates in place without creating backups.
    let dir3 = unique_temp_dir("rot-one");
    let paths3 = DaemonLogPaths::from_dir(dir3.clone());
    let mut writer3 = DiagnosticLogWriter::open(
        paths3.clone(),
        LogRotationPolicy {
            max_file_bytes: 160,
            max_files: 1,
        },
        Vec::new(),
        false,
    )
    .unwrap();
    writer3
        .write_record(DiagLogLevel::Info, "core", &"1".repeat(80))
        .unwrap();
    writer3
        .write_record(DiagLogLevel::Info, "core", &"2".repeat(80))
        .unwrap();
    assert!(!dir3.join("daemon.log.1").exists());
    let content3 = fs::read_to_string(&paths3.main_log).unwrap();
    assert!(!content3.contains("11111"));
    assert!(content3.contains("22222"));
    let _ = fs::remove_dir_all(&dir3);

    // 4) Startup bootstrap rotation moves oversized file to .1 and redirects matching fd (Unix).
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::io::AsRawFd;

        let dir4 = unique_temp_dir("rot-bootstrap");
        fs::create_dir_all(&dir4).unwrap();
        let boot_path = dir4.join(DAEMON_BOOTSTRAP_LOG_FILENAME);
        let mut old_writer = voxid::diagnostics::open_private_append_file(&boot_path).unwrap();
        old_writer.write_all(&[b'b'; 128]).unwrap();
        old_writer.flush().unwrap();
        let old_ino = fs::metadata(&boot_path).unwrap().ino();
        let raw_fd = old_writer.as_raw_fd();

        let rot =
            voxid::diagnostics::rotate_bootstrap_file_and_redirect_fds(&boot_path, 64, &[raw_fd])
                .unwrap()
                .expect("bootstrap should rotate");
        assert_eq!(rot.backup_path, dir4.join("daemon-bootstrap.log.1"));
        assert!(rot.backup_path.exists());
        assert_eq!(fs::metadata(&boot_path).unwrap().len(), 0);
        let new_ino = fs::metadata(&boot_path).unwrap().ino();
        assert_ne!(old_ino, new_ino);

        // Writing through the redirected fd now lands in the NEW daemon-bootstrap.log.
        old_writer.write_all(b"rebound\n").unwrap();
        old_writer.flush().unwrap();
        let new_contents = fs::read_to_string(&boot_path).unwrap();
        assert_eq!(new_contents, "rebound\n");
        let backup_contents = fs::read_to_string(&rot.backup_path).unwrap();
        assert!(!backup_contents.contains("rebound"));

        let _ = fs::remove_dir_all(&dir4);
    }
}

#[test]
fn adr0182_i6_a5_redact_log_message_and_local_bridge_debug() {
    let secrets = vec![
        "s3cr3t".to_string(),
        "s3cr3t!".to_string(),
        "ab".to_string(), // shorter than MIN_SECRET_REDACTION_LEN (4)
    ];

    let msg = "connect s3cr3t! then Authorization: Bearer abc123, enabled=true password=ab auth_token=tok999; token='xyz789'";
    let redacted = redact_log_message(msg, &secrets);
    assert!(!redacted.contains("s3cr3t!"));
    assert!(!redacted.contains("s3cr3t"));
    assert!(!redacted.contains("abc123"));
    assert!(!redacted.contains("tok999"));
    assert!(!redacted.contains("xyz789"));
    assert!(redacted.contains("Authorization: Bearer [REDACTED]"));
    assert!(redacted.contains("password=[REDACTED]"));
    assert!(redacted.contains("auth_token=[REDACTED]"));
    assert!(redacted.contains("token='[REDACTED]'"));
    // Short secret "ab" must not corrupt normal prose "enabled=true".
    assert!(redacted.contains("enabled=true"));

    // Empty secret list preserves normal log messages unchanged.
    assert_eq!(
        redact_log_message("clock_mode=FullDuplexCallback", &[]),
        "clock_mode=FullDuplexCallback"
    );

    // LocalBridgeConfig Debug redacts auth_token.
    let cfg = LocalBridgeConfig {
        enabled: true,
        port: 12345,
        auth_token: Some("super-secret-bridge-token".to_string()),
    };
    let dbg = format!("{cfg:?}");
    assert!(!dbg.contains("super-secret-bridge-token"));
    assert!(dbg.contains("[REDACTED]"));

    // UTC ISO-8601 millisecond formatting sanity.
    assert_eq!(format_utc_iso8601_ms(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(
        format_utc_iso8601_ms(1_735_689_600_123),
        "2025-01-01T00:00:00.123Z"
    );
}

#[test]
fn adr0182_i7_a4_metrics_logger_suppresses_unchanged_cycles() {
    let base = IoDiagnosticSnapshot {
        callbacks_processed: 100,
        input_xruns: 0,
        output_xruns: 0,
        capture_xruns: 0,
        capture_discard_events: 0,
        capture_discard_frames: 0,
        faulted_slots: 0,
        last_render_status: 0,
        clock_mode: IoClockMode::FullDuplexCallback,
        ..Default::default()
    };
    let mut tracker = DiagnosticMetricsTracker::new(base);

    // 10 consecutive unchanged cycles emit 0 lines even as callbacks increase.
    for i in 1..=10 {
        let snap = IoDiagnosticSnapshot {
            callbacks_processed: 100 + i * 50,
            ..base
        };
        assert!(
            tracker.evaluate(snap).is_none(),
            "cycle {i} should emit nothing"
        );
    }

    // Discard delta emits WARN once, then next steady cycle emits nothing.
    let with_discard = IoDiagnosticSnapshot {
        callbacks_processed: 700,
        capture_discard_events: 1,
        capture_discard_frames: 128,
        ..base
    };
    let (lvl, msg) = tracker.evaluate(with_discard).expect("discard emits WARN");
    assert_eq!(lvl, DiagLogLevel::Warn);
    assert!(msg.contains("delta_discard_events=1"));
    assert!(msg.contains("delta_discard_frames=128"));
    assert!(tracker.evaluate(with_discard).is_none());

    // Clock mode change emits INFO.
    let clock_change = IoDiagnosticSnapshot {
        clock_mode: IoClockMode::TimerFallback,
        ..with_discard
    };
    let (lvl2, msg2) = tracker
        .evaluate(clock_change)
        .expect("clock change emits INFO");
    assert_eq!(lvl2, DiagLogLevel::Info);
    assert!(msg2.contains("clock_mode=TimerFallback"));
}

#[test]
fn adr0182_i4_a3_capture_discard_counters_track_events_and_frames() {
    let block_frames = 128;
    let ring_capacity = 2048;
    let asrc = AsrcConfig::for_block_frames(block_frames, ring_capacity);
    let counters = Arc::new(CaptureDiagnosticCounters::default());
    let cfg = VoxidConfig::default();
    let (_cmd_tx, cmd_rx) = EngineCommandQueue::new(DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = WaveformRing::new(16);
    let mut graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).unwrap();
    let mut pool = CaptureBridgePool::new_with_counters(
        &[CaptureSlotConfig::with_asrc(
            "mic",
            48_000,
            ring_capacity,
            asrc,
        )],
        block_frames,
        Arc::clone(&counters),
    );
    let producer = pool.producer(0).unwrap();

    // Push above ASRC high watermark to force a discard inside consume_slots.
    let target_before_read = asrc.target_fill_frames + block_frames;
    let push_frames = (asrc.high_watermark_frames + 128).min(ring_capacity - 1);
    let samples = vec![[0.1_f32, 0.1_f32]; push_frames];
    let written = producer.push_stereo_frames(&samples);
    let expected_discard = written - target_before_read;
    // Simulate a capture xrun counter bump in the ring header.
    let mut out_mon = vec![[0.0_f32; 2]; block_frames];
    let mut out_bus = vec![[0.0_f32; 2]; block_frames];

    reset_thread_counters();
    set_thread_counting(true);

    let _ = pool.process_graph_block(&mut graph, &mut [&mut out_bus], &mut out_mon, block_frames);

    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    set_thread_counting(false);

    assert_eq!(allocs, 0, "consume_slots must not allocate");
    assert_eq!(deallocs, 0, "consume_slots must not deallocate");
    assert_eq!(counters.discard_events.load(Ordering::Relaxed), 1);
    assert_eq!(
        counters.discard_frames.load(Ordering::Relaxed),
        expected_discard as u64
    );
    assert_eq!(counters.xruns.load(Ordering::Relaxed), pool.xrun_count());
}

#[test]
fn adr0182_a3_io_stall_monitor_reports_recovery_trigger_reason() {
    let t0 = Instant::now();
    let mut monitor = IoStallMonitor::new(1, 10, t0);

    // No change -> None.
    assert!(
        monitor
            .evaluate_with_reason(IoClockMode::FullDuplexCallback, 11, 1, t0, false)
            .is_none()
    );

    // Generation bump -> CoreAudioGenerationBump { from: 1, to: 2 }.
    let bump = monitor.evaluate_with_reason(
        IoClockMode::FullDuplexCallback,
        11,
        2,
        t0 + Duration::from_millis(50),
        false,
    );
    assert_eq!(
        bump,
        Some(IoRecoveryTrigger::CoreAudioGenerationBump { from: 1, to: 2 })
    );

    // Callback stall after stall_threshold -> CallbackStall.
    let stalled_at = t0 + Duration::from_millis(600);
    let stall =
        monitor.evaluate_with_reason(IoClockMode::FullDuplexCallback, 11, 2, stalled_at, false);
    assert!(matches!(
        stall,
        Some(IoRecoveryTrigger::CallbackStall {
            callbacks_processed: 11,
            ..
        })
    ));

    // When restart is already in progress -> None.
    assert!(
        monitor
            .evaluate_with_reason(
                IoClockMode::FullDuplexCallback,
                11,
                3,
                stalled_at + Duration::from_secs(1),
                true,
            )
            .is_none()
    );
}

#[test]
fn adr0182_a3_non_rt_event_logging_records_lifecycle_and_warnings() {
    let dir = unique_temp_dir("lifecycle");
    let paths = DaemonLogPaths::from_dir(dir.clone());
    let mut cfg = VoxidConfig {
        obs_websocket: ObsWebSocketConfig {
            password: Some("obs-initial-secret".to_string()),
            ..Default::default()
        },
        local_bridge: LocalBridgeConfig {
            auth_token: Some("bridge-initial-token".to_string()),
            ..Default::default()
        },
        ..Default::default()
    };

    let secrets = collect_config_secrets(&cfg, Some("generated-token-9999"));
    let mut writer = DiagnosticLogWriter::open(
        paths.clone(),
        LogRotationPolicy::from(&cfg.logging),
        secrets,
        false,
    )
    .unwrap();

    writer
        .write_record(
            DiagLogLevel::Info,
            "daemon",
            "startup clock_mode=FullDuplexCallback secret=obs-initial-secret",
        )
        .unwrap();
    writer
        .write_record(
            DiagLogLevel::Warn,
            "io_recovery",
            "trigger=coreaudiod_generation_bump gen_token=generated-token-9999",
        )
        .unwrap();

    // Rotate secrets as on hot-reload / CommitConfig.
    cfg.obs_websocket.password = Some("obs-rotated-secret".to_string());
    writer.set_secrets(collect_config_secrets(&cfg, None));
    writer
        .write_record(
            DiagLogLevel::Info,
            "daemon",
            "stopped reason=shutdown leak=obs-rotated-secret\nline2",
        )
        .unwrap();

    let content = fs::read_to_string(&paths.main_log).unwrap();
    assert!(!content.contains("obs-initial-secret"));
    assert!(!content.contains("generated-token-9999"));
    assert!(!content.contains("obs-rotated-secret"));
    assert!(content.contains("clock_mode=FullDuplexCallback"));
    assert!(content.contains("trigger=coreaudiod_generation_bump"));
    assert!(content.contains("stopped reason=shutdown"));
    assert!(content.contains("[REDACTED]\\nline2"));
    assert_eq!(content.lines().count(), 3);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0182_a7_shared_ring_header_layout_unchanged() {
    assert_eq!(size_of::<SharedRingHeader>(), 48);
    assert_eq!(align_of::<SharedRingHeader>(), 8);
}

#[test]
fn adr0182_i11_a9_config_logging_default_and_validation_rejects_out_of_range() {
    let default_cfg = LoggingConfig::default();
    assert_eq!(default_cfg.dir, None);
    assert_eq!(default_cfg.max_file_bytes, DEFAULT_LOG_MAX_FILE_BYTES);
    assert_eq!(default_cfg.max_files, DEFAULT_LOG_MAX_FILES);
    assert_eq!(
        default_cfg.metrics_interval_ms,
        DEFAULT_LOG_METRICS_INTERVAL_MS
    );

    // Existing config without `[logging]` deserializes cleanly with defaults.
    let parsed = VoxidConfig::from_toml_str(
        "schema_version = 1\n[audio]\nsample_rate = 48000\nbuffer_frames = 256\n",
    )
    .unwrap();
    assert_eq!(parsed.logging, default_cfg);
    parsed.validate().unwrap();

    let bad_cases = [
        (
            LoggingConfig {
                max_file_bytes: MIN_LOG_MAX_FILE_BYTES - 1,
                ..default_cfg.clone()
            },
            "max_file_bytes",
        ),
        (
            LoggingConfig {
                max_file_bytes: MAX_LOG_MAX_FILE_BYTES + 1,
                ..default_cfg.clone()
            },
            "max_file_bytes",
        ),
        (
            LoggingConfig {
                max_files: MIN_LOG_MAX_FILES - 1,
                ..default_cfg.clone()
            },
            "max_files",
        ),
        (
            LoggingConfig {
                max_files: MAX_LOG_MAX_FILES + 1,
                ..default_cfg.clone()
            },
            "max_files",
        ),
        (
            LoggingConfig {
                metrics_interval_ms: MIN_LOG_METRICS_INTERVAL_MS - 1,
                ..default_cfg.clone()
            },
            "metrics_interval_ms",
        ),
        (
            LoggingConfig {
                metrics_interval_ms: MAX_LOG_METRICS_INTERVAL_MS + 1,
                ..default_cfg
            },
            "metrics_interval_ms",
        ),
    ];

    for (logging, expected_field) in bad_cases {
        let cfg = VoxidConfig {
            logging,
            ..VoxidConfig::default()
        };
        match cfg.validate() {
            Err(ValidationError::InvalidLoggingConfig { field, .. }) => {
                assert_eq!(field, expected_field);
            }
            other => panic!("expected InvalidLoggingConfig({expected_field}), got {other:?}"),
        }
    }
}

#[test]
fn adr0182_i10_a8_select_log_open_target_and_command_plan() {
    let dir = unique_temp_dir("open-target");
    let paths = DaemonLogPaths::from_dir(dir.clone());

    // Neither dir nor file exists -> error without creating anything.
    assert!(select_log_open_target(&paths).is_err());
    assert!(!dir.exists());
    assert!(!paths.main_log.exists());

    // Dir exists, daemon.log missing -> Dir target without creating empty daemon.log.
    fs::create_dir_all(&dir).unwrap();
    let dir_target = select_log_open_target(&paths).expect("dir target");
    assert!(matches!(dir_target, LogOpenTarget::Dir(ref p) if p.is_absolute()));
    assert!(!paths.main_log.exists());

    // daemon.log exists -> File target normalized to absolute path.
    fs::write(&paths.main_log, b"hello\n").unwrap();
    let file_target = select_log_open_target(&paths).expect("file target");
    assert!(matches!(file_target, LogOpenTarget::File(ref p) if p.is_absolute()));

    // Special shell characters remain single unsplit argument in all OS plans.
    let tricky_file = LogOpenTarget::File(PathBuf::from("/tmp/voxid logs/a&b%c/daemon.log"));
    let tricky_dir = LogOpenTarget::Dir(PathBuf::from("/tmp/voxid logs/a&b%c"));

    let mac_file = plan_open_logs_command(LogOpenOs::MacOs, &tricky_file);
    assert_eq!(mac_file.program, "/usr/bin/open");
    assert_eq!(mac_file.args.len(), 2);
    assert_eq!(mac_file.args[0], "-t");
    assert_eq!(mac_file.args[1], "/tmp/voxid logs/a&b%c/daemon.log");

    let mac_dir = plan_open_logs_command(LogOpenOs::MacOs, &tricky_dir);
    assert_eq!(mac_dir.program, "/usr/bin/open");
    assert_eq!(mac_dir.args.len(), 1);
    assert_eq!(mac_dir.args[0], "/tmp/voxid logs/a&b%c");

    let linux_file = plan_open_logs_command(LogOpenOs::Linux, &tricky_file);
    assert_eq!(linux_file.program, "xdg-open");
    assert_eq!(linux_file.args.len(), 1);
    assert_eq!(linux_file.args[0], "/tmp/voxid logs/a&b%c/daemon.log");

    let win_file = plan_open_logs_command(LogOpenOs::Windows, &tricky_file);
    assert_eq!(win_file.program, "explorer.exe");
    assert_eq!(win_file.args.len(), 1);
    assert_eq!(win_file.args[0], "/tmp/voxid logs/a&b%c/daemon.log");

    let win_dir = plan_open_logs_command(LogOpenOs::Windows, &tricky_dir);
    assert_eq!(win_dir.program, "explorer.exe");
    assert_eq!(win_dir.args.len(), 1);
    assert_eq!(win_dir.args[0], "/tmp/voxid logs/a&b%c");

    let _ = fs::remove_dir_all(&dir);
}
