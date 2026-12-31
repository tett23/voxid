//! Unit and GPUI integration tests for root ADR 0197:
//! structured faulted device diagnostics, WCAG 2.5.8 status pill height and affordance,
//! plain-language modal without duplicate titles, collapsible `Details / Advanced`,
//! safe-buffer hiding at >= 512 frames, and one-click recovery via `dispatch_action`.

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{AppContext, VisualTestContext, px, size};
use voxid::config::{
    InputDevice, InputSourceKind, OutputDevice, OutputTargetKind, SeButtonConfig, SeQueueConfig,
    VoxidConfig,
};
use voxid::driver::{Compatibility, MicrophonePermission, PreflightReport, SystemAudioPermission};
use voxid::engine::{
    AudioEngineRuntime, FaultReasonKind, FaultedDeviceDirection, FaultedDeviceEntry,
    FaultedSourceKind, IoDiagnosticsSnapshot, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
    RuntimeMode, classify_fault_reason, commit_config_on_runtime, engine_endpoint,
    negotiate_hello_response,
};
use voxid::file_source::SymphoniaAudioDecoder;
use voxid::fs as vfs;
use voxid::ui_state::{AudioEngineStatus, ChannelId, DeviceLatencyMetrics, IoClockMode};
use voxid_gui::app::{AudioFilePicker, PickerKind, VoxidApp};
use voxid_gui::bridge::{GuiEngineBridge, OUTPUT_CHANNEL_ID_OFFSET};
use voxid_gui::degraded::{
    DegradedAction, DegradedDiagnosisInput, DiagnosisSeverity, SAFE_BUFFER_FRAMES,
    describe_faulted_device, diagnose_degraded_status,
};
use voxid_gui::tray::DaemonLifecycleState;
use voxid_gui::ui::tokens::WCAG_TARGET_MIN_PX;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir =
        PathBuf::from("/tmp").join(format!("vx197g-{label}-{}-{n}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_silent_wav(path: &std::path::Path) {
    let sample_rate: u32 = 48_000;
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let frames: u32 = 480;
    let data_bytes = frames * u32::from(channels) * u32::from(bits_per_sample / 8);
    let byte_rate = sample_rate * u32::from(channels) * u32::from(bits_per_sample / 8);
    let block_align = channels * (bits_per_sample / 8);

    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits_per_sample.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    wav.resize(44 + data_bytes as usize, 0);
    fs::write(path, wav).unwrap();
}

fn healthy_status(buffer_frames: u32) -> AudioEngineStatus {
    AudioEngineStatus {
        running: true,
        sample_rate_hz: 48_000,
        block_size_frames: buffer_frames,
        estimated_latency_ms: 8.0,
        latency_metrics: DeviceLatencyMetrics {
            actual_buffer_frames: buffer_frames,
            ..Default::default()
        },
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
        config_revision: 0,
    }
}

fn compatible_preflight() -> PreflightReport {
    PreflightReport {
        compatibility: Compatibility::Compatible,
        microphone: MicrophonePermission::Authorized,
        system_audio: SystemAudioPermission::Authorized,
        warnings: Vec::new(),
        virtual_routing_ready: true,
    }
}

struct MockAudioFilePicker {
    supported: bool,
    response: Option<String>,
    calls: Arc<AtomicUsize>,
}

impl AudioFilePicker for MockAudioFilePicker {
    fn is_supported(&self) -> bool {
        self.supported
    }

    fn pick_audio_file(&self, _prompt: &str) -> Option<String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.response.clone()
    }
}

#[test]
fn adr0197_i1_a2_faulted_device_snapshot_compat_file_missing_and_redaction() {
    // Construct representative entries for all 4 FaultedSourceKind variants.
    let entries = vec![
        FaultedDeviceEntry {
            device_id: "in-7".to_string(),
            display_name: "AirPods Pro".to_string(),
            source_kind: FaultedSourceKind::Input,
            direction: Some(FaultedDeviceDirection::Input),
            driver_device: Some("30-A7-F5-2A-AD-E3:input".to_string()),
            reason_kind: FaultReasonKind::DeviceNotFound,
            raw_error: "no macOS input device found Authorization: Bearer SecretTok999".to_string(),
        },
        FaultedDeviceEntry {
            device_id: "out-2".to_string(),
            display_name: "Studio Monitors".to_string(),
            source_kind: FaultedSourceKind::OutputBus,
            direction: Some(FaultedDeviceDirection::Output),
            driver_device: Some("studio-out".to_string()),
            reason_kind: FaultReasonKind::StreamOpenFailed,
            raw_error: "OSStatus -536870201 password=mysecretpw".to_string(),
        },
        FaultedDeviceEntry {
            device_id: "master-output".to_string(),
            display_name: "Main Speakers".to_string(),
            source_kind: FaultedSourceKind::MasterOutput,
            direction: Some(FaultedDeviceDirection::Output),
            driver_device: Some("main-uid".to_string()),
            reason_kind: FaultReasonKind::DeviceNotFound,
            raw_error: "no macOS output device found".to_string(),
        },
        FaultedDeviceEntry {
            device_id: "se-1".to_string(),
            display_name: "Airhorn".to_string(),
            source_kind: FaultedSourceKind::SeButton,
            direction: None,
            driver_device: Some("assets/missing_airhorn.wav".to_string()),
            reason_kind: FaultReasonKind::FileMissing,
            raw_error: "file not found token=abcd1234".to_string(),
        },
    ];
    let snap = IoDiagnosticsSnapshot {
        io_state: voxid::engine::IoState::Running,
        recording_closed: false,
        clock_mode: IoClockMode::OutputCallbackDirect,
        faulted_slots: 1,
        recent_warnings: Vec::new(),
        capture_stream_metrics: Vec::new(),
        faulted_devices: entries.clone(),
    };
    assert_eq!(snap.faulted_devices.len(), 4);

    // Reason classification.
    assert_eq!(
        classify_fault_reason("no macOS input device found", false),
        FaultReasonKind::DeviceNotFound
    );
    assert_eq!(
        classify_fault_reason("permission denied by TCC", false),
        FaultReasonKind::PermissionDenied
    );
    assert_eq!(
        classify_fault_reason("decode failed", true),
        FaultReasonKind::FileMissing
    );
    assert_eq!(
        classify_fault_reason("sample rate mismatch", false),
        FaultReasonKind::SampleRateMismatch
    );
    assert_eq!(
        classify_fault_reason("OSStatus -536870201 stream open failed", false),
        FaultReasonKind::StreamOpenFailed
    );
    assert_eq!(
        classify_fault_reason("mystery", false),
        FaultReasonKind::Unknown
    );

    // Redaction of secrets >= 4 chars and structured keys.
    let secrets = vec!["mysecretpw".to_string(), "xyz".to_string()];
    let desc = describe_faulted_device(&entries[0], &secrets);
    assert!(!desc.technical_detail.contains("SecretTok999"));
    assert!(desc.technical_detail.contains("[REDACTED]"));
    let desc_out = describe_faulted_device(&entries[1], &secrets);
    assert!(!desc_out.technical_detail.contains("mysecretpw"));
    assert!(desc_out.technical_detail.contains("[REDACTED]"));

    // Runtime `load_file_sources` records missing Input and SeButton and clears disabled inputs.
    let dir = temp_dir("file-faults");
    let mut cfg = VoxidConfig::default();
    deck_support::add_bgm_track(
        &mut cfg,
        "bgm-1",
        "BGM Loop",
        dir.join("missing_bgm.wav").to_string_lossy().to_string(),
    );
    cfg.se_queues.push(SeQueueConfig {
        id: "q1".to_string(),
        name: "Default Queue".to_string(),
        max_queue_len: 4,
    });
    cfg.se_buttons.push(SeButtonConfig {
        id: "se-1".to_string(),
        label: "Airhorn".to_string(),
        queue_id: "q1".to_string(),
        asset_path: dir.join("missing_se.wav").to_string_lossy().to_string(),
        shortcut: None,
    });

    let mut rt = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::AttachedClient)
        .expect("runtime");
    let failures = rt.load_file_sources(&SymphoniaAudioDecoder);
    assert_eq!(failures.len(), 2);
    assert_eq!(rt.file_source_faults().len(), 2);
    assert!(rt.file_source_faults().iter().any(|f| {
        f.device_id == "bgm-1"
            && f.source_kind == FaultedSourceKind::BgmTrack
            && f.direction.is_none()
            && f.reason_kind == FaultReasonKind::FileMissing
    }));
    assert!(rt.file_source_faults().iter().any(|f| {
        f.device_id == "se-1"
            && f.source_kind == FaultedSourceKind::SeButton
            && f.direction.is_none()
            && f.reason_kind == FaultReasonKind::FileMissing
    }));

    // Fix SE button file via `commit_config_on_runtime` (requires_stream_rebuild == false)
    // and disable BGM input -> all file_source_faults clear!
    let valid_wav = dir.join("valid_se.wav");
    write_silent_wav(&valid_wav);
    let mut fixed = cfg.clone();
    fixed.inputs[0].enabled = false;
    fixed.se_buttons[0].asset_path = valid_wav.to_string_lossy().to_string();
    commit_config_on_runtime(&mut rt, fixed, None).expect("commit fixed config");
    assert!(
        rt.file_source_faults().is_empty(),
        "expected file_source_faults cleared, got {:?}",
        rt.file_source_faults()
    );

    // Bridge `is_audio_degraded()` detects `faulted_devices` from missing file source.
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &cfg).unwrap();
    let bridge = GuiEngineBridge::startup_for_test(cfg_path, dir.clone()).expect("bridge");
    assert!(
        bridge.is_audio_degraded(),
        "bridge must report degraded when missing file source exists"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0197_i2_a1_top_bar_status_pill_min_height_and_affordance(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("pill-height");
    let cfg_path = dir.join("config.toml");
    let cfg = VoxidConfig::default();
    vfs::save_config(&cfg_path, &cfg).unwrap();

    for (w, h) in [(1360.0_f32, 860.0_f32), (680.0_f32, 720.0_f32)] {
        let window = cx.open_window(size(px(w), px(h)), |_w, cx| {
            VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), dir.clone())
        });
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        vcx.run_until_parked();

        // ACTIVE state: height >= 24px, no Fix cue, fits inside top-bar-status-row.
        window
            .update(&mut vcx, |app, _w, cx| {
                app.state.audio_status = healthy_status(256);
                app.state.cpu_usage_pct = None;
                app.last_error = None;
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let row = vcx.debug_bounds("top-bar-status-row").expect("status row");
        let active_bounds = vcx.debug_bounds("audio-status-label").expect("pill");
        assert!(
            f32::from(active_bounds.size.height) >= WCAG_TARGET_MIN_PX,
            "ACTIVE pill height {} < {} at {w}x{h}",
            f32::from(active_bounds.size.height),
            WCAG_TARGET_MIN_PX
        );
        assert!(
            active_bounds.right() <= row.right() + px(1.0),
            "ACTIVE pill overflows status row at {w}x{h}: pill={active_bounds:?} row={row:?}"
        );
        assert!(
            vcx.debug_bounds("audio-status-fix-cue").is_none(),
            "ACTIVE pill must not render Fix cue"
        );

        // ACTIVE with CPU label grows wider and stays left-aligned.
        window
            .update(&mut vcx, |app, _w, cx| {
                app.state.cpu_usage_pct = Some(12.3);
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let cpu_bounds = vcx.debug_bounds("audio-status-label").expect("pill cpu");
        assert!(cpu_bounds.size.width > active_bounds.size.width);
        assert!((f32::from(cpu_bounds.left()) - f32::from(active_bounds.left())).abs() < 1.0);

        // STOPPED state: height >= 24px, Fix cue present, fits inside status row.
        window
            .update(&mut vcx, |app, _w, cx| {
                app.state.audio_status.running = false;
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let stopped_bounds = vcx
            .debug_bounds("audio-status-label")
            .expect("pill stopped");
        assert!(f32::from(stopped_bounds.size.height) >= WCAG_TARGET_MIN_PX);
        assert!(
            stopped_bounds.right() <= row.right() + px(1.0),
            "STOPPED pill overflows status row at {w}x{h}"
        );
        assert!(
            vcx.debug_bounds("audio-status-fix-cue").is_some(),
            "STOPPED pill must render Warning + Fix + ChevronRight cue"
        );

        // DEGRADED state: height >= 24px, Fix cue present, fits inside status row.
        window
            .update(&mut vcx, |app, _w, cx| {
                app.state.audio_status.running = true;
                app.last_error = Some("transient fault".to_string());
                cx.notify();
            })
            .unwrap();
        vcx.run_until_parked();
        let degraded_bounds = vcx
            .debug_bounds("audio-status-label")
            .expect("pill degraded");
        assert!(f32::from(degraded_bounds.size.height) >= WCAG_TARGET_MIN_PX);
        assert!(
            degraded_bounds.right() <= row.right() + px(1.0),
            "DEGRADED pill overflows status row at {w}x{h}"
        );
        assert!(
            vcx.debug_bounds("audio-status-fix-cue").is_some(),
            "DEGRADED pill must render Warning + Fix + ChevronRight cue"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0197_i3_a4_modal_no_duplicate_title_and_advanced_collapsed(cx: &mut gpui::TestAppContext) {
    let entry = FaultedDeviceEntry {
        device_id: "in-7".to_string(),
        display_name: "AirPods Pro".to_string(),
        source_kind: FaultedSourceKind::Input,
        direction: Some(FaultedDeviceDirection::Input),
        driver_device: Some("30-A7-F5-2A-AD-E3:input".to_string()),
        reason_kind: FaultReasonKind::DeviceNotFound,
        raw_error: "capture stream open failed for input in-7".to_string(),
    };
    let diag = IoDiagnosticsSnapshot {
        io_state: voxid::engine::IoState::Running,
        recording_closed: false,
        clock_mode: IoClockMode::OutputCallbackDirect,
        faulted_slots: 1,
        recent_warnings: vec![entry.raw_error.clone()],
        capture_stream_metrics: Vec::new(),
        faulted_devices: vec![entry],
    };
    let status = healthy_status(512);
    let lifecycle = DaemonLifecycleState::Running { pid: Some(1) };
    let preflight = compatible_preflight();
    let d = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::AttachedClient),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 512,
        is_degraded: true,
        has_io_driver: true,
        io_diagnostics: Some(&diag),
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &lifecycle,
        preflight: &preflight,
        last_error: None,
        secrets: &[],
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });

    assert_ne!(d.headline, d.summary_line);
    assert_eq!(d.device_cards.len(), 1);
    assert_ne!(d.headline, d.device_cards[0].friendly_title);
    assert_ne!(d.summary_line, d.device_cards[0].friendly_title);
    assert!(
        !d.actions.iter().any(|a| matches!(
            a.action,
            DegradedAction::OpenDriverSettings
                | DegradedAction::OpenLogs
                | DegradedAction::CopyDiagnosticSummary
        )),
        "developer actions must stay inside Details / Advanced"
    );
    assert!(
        d.advanced_actions
            .iter()
            .any(|a| a.action == DegradedAction::OpenLogs)
    );
    assert!(
        d.advanced_actions
            .iter()
            .any(|a| a.action == DegradedAction::OpenDriverSettings)
    );
    assert!(
        d.advanced_actions
            .iter()
            .any(|a| a.action == DegradedAction::CopyDiagnosticSummary)
    );

    // Visual check: Details / Advanced is collapsed initially and expands on click.
    let dir = temp_dir("modal-adv");
    let cfg_path = dir.join("config.toml");
    vfs::save_config(&cfg_path, &VoxidConfig::default()).unwrap();
    let window = cx.open_window(size(px(1360.0), px(860.0)), |_w, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _w, cx| {
            app.open_degraded_diagnosis_modal();
            assert!(!app.degraded_diagnosis_modal.details_expanded);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("degraded-details-panel").is_none());

    let toggle = vcx
        .debug_bounds("degraded-details-toggle")
        .expect("Details / Advanced toggle must render")
        .center();
    vcx.simulate_click(toggle, gpui::Modifiers::default());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("degraded-details-panel").is_some(),
        "Details / Advanced panel must expand when clicked"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0197_i4_a3_safe_buffer_hidden_when_at_or_above_512() {
    let lifecycle = DaemonLifecycleState::Running { pid: Some(1) };
    let preflight = compatible_preflight();

    for (frames, expect_present) in [(256_u32, true), (511, true), (512, false), (1024, false)] {
        let mut status = healthy_status(frames);
        status.clock_mode = IoClockMode::TimerFallback;
        let d = diagnose_degraded_status(&DegradedDiagnosisInput {
            runtime_mode: Some(RuntimeMode::AttachedClient),
            audio_status: &status,
            planned_clock_mode: IoClockMode::OutputCallbackDirect,
            configured_buffer_frames: frames,
            is_degraded: true,
            has_io_driver: true,
            io_diagnostics: None,
            io_diagnostics_unavailable_over_ipc: false,
            daemon_lifecycle: &lifecycle,
            preflight: &preflight,
            last_error: None,
            secrets: &[],
            io_driver_restarting: false,
            buffer_switch_in_progress: false,
            driver_operation_in_progress: false,
            os_settings_supported: true,
        });
        let found = d.actions.iter().any(|a| {
            a.action
                == DegradedAction::SwitchToSafeBuffer {
                    target_frames: SAFE_BUFFER_FRAMES,
                }
        });
        assert_eq!(found, expect_present, "frames={frames}");
    }
}

#[test]
fn adr0197_i5_a4_reason_specific_actions_and_legacy_daemon_fallback() {
    let status = healthy_status(512);
    let lifecycle = DaemonLifecycleState::Running { pid: Some(1) };
    let preflight = compatible_preflight();

    // SeButton FileMissing must NOT include TurnOffChannel (I5).
    let se_diag = IoDiagnosticsSnapshot {
        faulted_devices: vec![FaultedDeviceEntry {
            device_id: "se-1".to_string(),
            display_name: "Airhorn".to_string(),
            source_kind: FaultedSourceKind::SeButton,
            direction: None,
            driver_device: Some("assets/missing.wav".to_string()),
            reason_kind: FaultReasonKind::FileMissing,
            raw_error: "file not found".to_string(),
        }],
        ..Default::default()
    };
    let d_se = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::AttachedClient),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 512,
        is_degraded: true,
        has_io_driver: true,
        io_diagnostics: Some(&se_diag),
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &lifecycle,
        preflight: &preflight,
        last_error: None,
        secrets: &[],
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(
        !d_se.device_cards[0]
            .actions
            .iter()
            .any(|a| matches!(a.action, DegradedAction::TurnOffChannel { .. })),
        "SeButton must never show Turn Off"
    );
    assert!(
        d_se.device_cards[0]
            .actions
            .iter()
            .any(|a| matches!(a.action, DegradedAction::ChooseAudioFile { .. }) && a.enabled)
    );

    // MasterOutput DeviceNotFound must NOT show TurnOffChannel.
    let master_diag = IoDiagnosticsSnapshot {
        faulted_devices: vec![FaultedDeviceEntry {
            device_id: "master-output".to_string(),
            display_name: "Main Speakers".to_string(),
            source_kind: FaultedSourceKind::MasterOutput,
            direction: Some(FaultedDeviceDirection::Output),
            driver_device: Some("main".to_string()),
            reason_kind: FaultReasonKind::DeviceNotFound,
            raw_error: "no macOS output device found".to_string(),
        }],
        ..Default::default()
    };
    let d_master = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::AttachedClient),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 512,
        is_degraded: true,
        has_io_driver: true,
        io_diagnostics: Some(&master_diag),
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &lifecycle,
        preflight: &preflight,
        last_error: None,
        secrets: &[],
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(
        !d_master.device_cards[0]
            .actions
            .iter()
            .any(|a| matches!(a.action, DegradedAction::TurnOffChannel { .. }))
    );

    // Non-macOS PermissionDenied (`os_settings_supported == false`) must NOT show settings buttons.
    let perm_preflight = PreflightReport {
        microphone: MicrophonePermission::Denied,
        system_audio: SystemAudioPermission::Denied,
        ..compatible_preflight()
    };
    let d_non_macos = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::AttachedClient),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 512,
        is_degraded: true,
        has_io_driver: true,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &lifecycle,
        preflight: &perm_preflight,
        last_error: None,
        secrets: &[],
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: false,
    });
    assert!(!d_non_macos.actions.iter().any(|a| matches!(
        a.action,
        DegradedAction::OpenMicrophoneSettings
            | DegradedAction::OpenSystemAudioSettings
            | DegradedAction::RequestMicrophoneAccess
            | DegradedAction::RequestSystemAudioAccess
    )));
    assert!(d_non_macos.actions.iter().any(|a| a.enabled));

    // Legacy daemon fallback (`faulted_devices` empty, `faulted_slots == 1`) offers Retry.
    let legacy_diag = IoDiagnosticsSnapshot {
        io_state: voxid::engine::IoState::Running,
        recording_closed: false,
        clock_mode: IoClockMode::OutputCallbackDirect,
        faulted_slots: 1,
        recent_warnings: Vec::new(),
        capture_stream_metrics: Vec::new(),
        faulted_devices: Vec::new(),
    };
    let d_legacy = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::AttachedClient),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 512,
        is_degraded: true,
        has_io_driver: false,
        io_diagnostics: Some(&legacy_diag),
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &lifecycle,
        preflight: &preflight,
        last_error: None,
        secrets: &[],
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert_eq!(d_legacy.severity, DiagnosisSeverity::Degraded);
    assert!(
        d_legacy
            .actions
            .iter()
            .any(|a| a.label == "Retry" && a.enabled)
    );
}

#[gpui::test]
fn adr0197_i6_a3_turn_off_and_file_reselect_restores_active_via_dispatch_action(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("recovery-197");
    let cfg_path = dir.join("config.toml");
    let valid_wav = dir.join("valid_bgm.wav");
    write_silent_wav(&valid_wav);

    let mut cfg = VoxidConfig::default();
    let mut airpods = InputDevice::new("in-7", "AirPods Pro");
    airpods.source_kind = InputSourceKind::PhysicalDevice;
    airpods.driver_device = Some("30-A7-F5-2A-AD-E3:input".to_string());
    cfg.inputs.push(airpods);

    deck_support::add_bgm_track(
        &mut cfg,
        "bgm-1",
        "BGM Loop",
        dir.join("missing_bgm.wav").to_string_lossy().to_string(),
    );

    let mut out = OutputDevice::new("out-1", "Studio Out");
    out.target_kind = OutputTargetKind::PhysicalDevice;
    cfg.outputs.push(out);

    cfg.se_queues.push(SeQueueConfig {
        id: "q1".to_string(),
        name: "Queue 1".to_string(),
        max_queue_len: 4,
    });
    cfg.se_buttons.push(SeButtonConfig {
        id: "se-1".to_string(),
        label: "Airhorn".to_string(),
        queue_id: "q1".to_string(),
        asset_path: dir.join("missing_se.wav").to_string_lossy().to_string(),
        shortcut: None,
    });
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let app =
        cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone()));
    let picker_calls = Arc::new(AtomicUsize::new(0));
    let valid_wav_str = valid_wav.to_string_lossy().to_string();

    app.update(cx, |this, _cx| {
        this.state.audio_status = healthy_status(512);
        this.driver_mut_for_test()
            .set_preflight_for_test(compatible_preflight());
        this.set_audio_file_picker_for_test(Box::new(MockAudioFilePicker {
            supported: true,
            response: Some(valid_wav_str.clone()),
            calls: Arc::clone(&picker_calls),
        }));

        // 1. Turn Off "AirPods Pro" via dispatch_action -> enabled == false.
        assert!(
            this.trigger_degraded_action(DegradedAction::TurnOffChannel {
                device_id: "in-7".to_string(),
                direction: FaultedDeviceDirection::Input,
                display_name: "AirPods Pro".to_string(),
            })
        );
        assert!(
            !this
                .desired_config
                .inputs
                .iter()
                .find(|d| d.id == "in-7")
                .expect("in-7 exists")
                .enabled
        );

        // 2. Choose Another Device for OutputBus uses OUTPUT_CHANNEL_ID_OFFSET and resets on escape.
        this.open_degraded_diagnosis_modal();
        assert!(
            this.trigger_degraded_action(DegradedAction::ChooseAnotherDevice {
                device_id: "out-1".to_string(),
                source_kind: FaultedSourceKind::OutputBus,
                direction: FaultedDeviceDirection::Output,
            })
        );
        assert_eq!(this.ui.picker_kind(), Some(PickerKind::OutputTarget));
        assert_eq!(
            this.ui.picker_replace_channel(),
            Some(ChannelId(OUTPUT_CHANNEL_ID_OFFSET))
        );
        let _ = this.handle_escape_key();
        assert_eq!(this.ui.picker(), None);

        // 3. Choose Audio File for missing BgmTrack and SeButton clears file_source_faults.
        assert!(
            this.trigger_degraded_action(DegradedAction::ChooseAudioFile {
                source_id: "bgm-1".to_string(),
                source_kind: FaultedSourceKind::BgmTrack,
            })
        );
        this.finish_loading_audio_for_test();
        assert!(
            this.trigger_degraded_action(DegradedAction::ChooseAudioFile {
                source_id: "se-1".to_string(),
                source_kind: FaultedSourceKind::SeButton,
            })
        );
        this.finish_loading_audio_for_test();
        assert_eq!(picker_calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            this.desired_config
                .bgm_deck
                .tracks
                .iter()
                .find(|t| t.id == "bgm-1")
                .map(|t| t.path.as_str()),
            Some(valid_wav_str.as_str())
        );
        assert_eq!(this.desired_config.se_buttons[0].asset_path, valid_wav_str);
        assert_eq!(
            this.current_degraded_diagnosis().severity,
            DiagnosisSeverity::Healthy
        );
    });

    // 4. Verify AttachedClient CommitConfig reloads file sources and clears faulted_devices.
    let rt_dir = temp_dir("attached-197");
    let rt_cfg_path = rt_dir.join("config.toml");
    let mut attached_cfg = VoxidConfig::default();
    attached_cfg.se_queues.push(SeQueueConfig {
        id: "q1".to_string(),
        name: "Queue 1".to_string(),
        max_queue_len: 4,
    });
    attached_cfg.se_buttons.push(SeButtonConfig {
        id: "se-1".to_string(),
        label: "Airhorn".to_string(),
        queue_id: "q1".to_string(),
        asset_path: rt_dir.join("missing.wav").to_string_lossy().to_string(),
        shortcut: None,
    });
    vfs::save_config(&rt_cfg_path, &attached_cfg).unwrap();
    let _lock = RuntimeLock::acquire(&rt_dir).expect("lock");
    let sock_path = engine_endpoint(&rt_dir);
    let server = IpcServer::bind(&sock_path).expect("bind");
    let runtime = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(attached_cfg.clone(), RuntimeMode::HeadlessDaemon)
            .unwrap(),
    ));
    let _ = runtime
        .lock()
        .unwrap()
        .load_file_sources(&SymphoniaAudioDecoder);
    assert_eq!(runtime.lock().unwrap().file_source_faults().len(), 1);

    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let rt_srv = Arc::clone(&runtime);
    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| match req {
                IpcRequest::Hello { protocol_version } => {
                    let rt = rt_srv.lock().unwrap();
                    negotiate_hello_response(protocol_version, None, rt.config_revision())
                }
                IpcRequest::Status => IpcResponse::Status(healthy_status(512)),
                IpcRequest::GetConfig => {
                    IpcResponse::Config(rt_srv.lock().unwrap().config().clone())
                }
                IpcRequest::CommitConfig { config } => {
                    let mut rt = rt_srv.lock().unwrap();
                    let _ = commit_config_on_runtime(&mut rt, *config, None);
                    IpcResponse::Config(rt.config().clone())
                }
                IpcRequest::ReloadConfig => {
                    let mut rt = rt_srv.lock().unwrap();
                    let disk_cfg = vfs::load_config(&rt_cfg_path).unwrap().unwrap();
                    let _ = commit_config_on_runtime(&mut rt, disk_cfg, None);
                    IpcResponse::Ok
                }
                IpcRequest::IoDiagnostics => {
                    let rt = rt_srv.lock().unwrap();
                    IpcResponse::IoDiagnostics(IoDiagnosticsSnapshot {
                        io_state: voxid::engine::IoState::Running,
                        recording_closed: false,
                        clock_mode: IoClockMode::OutputCallbackDirect,
                        faulted_slots: 0,
                        recent_warnings: Vec::new(),
                        capture_stream_metrics: Vec::new(),
                        faulted_devices: rt.file_source_faults().to_vec(),
                    })
                }
                _ => IpcResponse::Ok,
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let mut bridge = GuiEngineBridge::startup_with_spawner(
        rt_dir.join("config.toml"),
        rt_dir.clone(),
        Duration::from_secs(1),
        |_, _, _| {
            Err(voxid::engine::EngineError::Ipc(
                "should not spawn".to_string(),
            ))
        },
    )
    .expect("attach");
    assert!(bridge.is_audio_degraded());

    let mut fixed_cfg = attached_cfg.clone();
    fixed_cfg.se_buttons[0].asset_path = valid_wav_str;
    bridge.commit(fixed_cfg).expect("commit fixed SE path");
    bridge.finish_background_commit_for_test().unwrap();
    let refreshed = bridge.refresh_io_diagnostics().expect("refresh diag");
    assert!(refreshed.faulted_devices.is_empty());
    assert!(!bridge.is_audio_degraded());

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&rt_dir);
    let _ = fs::remove_dir_all(&dir);
}
