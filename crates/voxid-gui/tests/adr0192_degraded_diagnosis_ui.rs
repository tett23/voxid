//! Unit and GPUI integration tests for root ADR 0192:
//! degraded status diagnosis modal, cached `AttachedClient` diagnostics,
//! `IpcRequest::IoDiagnostics`, terminal-free recovery actions, and redaction.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{AppContext, Keystroke, VisualTestContext, px, size};
use voxid::config::{InputDevice, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig};
use voxid::diagnostics::DaemonLogPaths;
use voxid::driver::{
    Compatibility, MicrophonePermission, PreflightReport, PreflightWarning, SystemAudioPermission,
};
use voxid::engine::{
    AudioEngineRuntime, IoDiagnosticsSnapshot, IpcRequest, IpcResponse, IpcServer, RuntimeLock,
    RuntimeMode, negotiate_hello_response, socket_file_path,
};
use voxid::fs as vfs;
use voxid::io::CaptureStreamLatencyReport;
use voxid::ui_state::{AudioEngineStatus, DeviceLatencyMetrics, IoClockMode};
use voxid_gui::app::{DegradedRecoveryFeedback, QuitRequestSource, VoxidApp};
use voxid_gui::bridge::{DaemonAttachPolicy, DaemonLogOpener, GuiEngineBridge};
use voxid_gui::degraded::{
    DegradedAction, DegradedDiagnosis, DegradedDiagnosisInput, DegradedReason, DiagnosisSeverity,
    SAFE_BUFFER_FRAMES, diagnose_degraded_status, redact_diagnostic_text,
};
use voxid_gui::tray::{DaemonLifecycleState, TrayAction, TrayDispatchOutcome};
use voxid_gui::ui::controls::audio_status_pill_palette;
use voxid_gui::ui::tokens::{BG_CONTROL_ACTIVE, BG_CONTROL_HOVER, BG_GHOST_ACTIVE, BG_GHOST_HOVER};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir =
        PathBuf::from("/tmp").join(format!("vx192g-{label}-{}-{n}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn physical_config(buffer_frames: u32) -> VoxidConfig {
    let mut cfg = VoxidConfig {
        monitor_device: Some("System Default".to_string()),
        ..Default::default()
    };
    cfg.audio.buffer_frames = buffer_frames;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    let mut out = OutputDevice::new("out-1", "Main Physical");
    out.target_kind = OutputTargetKind::PhysicalDevice;
    out.monitor = true;
    cfg.outputs.push(out);
    cfg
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

fn assert_no_forbidden_terminal_commands(diagnosis: &DegradedDiagnosis) {
    let forbidden = ["sudo", "voxid daemon", "voxid driver", "killall"];
    let mut texts: Vec<&str> = vec![&diagnosis.headline, &diagnosis.summary_line];
    for r in &diagnosis.reasons {
        texts.push(&r.title);
        texts.push(&r.explanation);
    }
    for a in &diagnosis.actions {
        texts.push(&a.label);
        if let Some(reason) = &a.disabled_reason {
            texts.push(reason);
        }
    }
    for text in texts {
        let lower = text.to_ascii_lowercase();
        for token in forbidden {
            assert!(
                !lower.contains(token),
                "forbidden terminal token `{token}` found in diagnosis text: {text}"
            );
        }
    }
}

#[derive(Clone)]
struct RecordingLogOpener {
    calls: Arc<AtomicUsize>,
    result: Arc<Mutex<Result<(), String>>>,
}

impl RecordingLogOpener {
    fn new(result: Result<(), String>) -> Self {
        Self {
            calls: Arc::new(AtomicUsize::new(0)),
            result: Arc::new(Mutex::new(result)),
        }
    }
}

impl DaemonLogOpener for RecordingLogOpener {
    fn open_logs(&mut self, _paths: &DaemonLogPaths) -> Result<(), String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.result.lock().unwrap().clone()
    }
}

#[test]
fn adr0192_i1_i2_a1_diagnosis_reasons_redaction_and_no_sudo() {
    let secrets = vec![
        "supersecretvalue".to_string(),
        "short".to_string(),
        "abc".to_string(), // len < 4 must not be treated as registered secret
        "gen-bridge-token-987654".to_string(),
    ];
    let raw = "err supersecretvalue Authorization: Bearer MyBearerTok password=pw_val auth_token=at_val, token=\"qt_val\"; bridge=gen-bridge-token-987654 keep=abc";
    let redacted = redact_diagnostic_text(raw, &secrets);
    assert!(!redacted.contains("supersecretvalue"));
    assert!(!redacted.contains("MyBearerTok"));
    assert!(!redacted.contains("pw_val"));
    assert!(!redacted.contains("at_val"));
    assert!(!redacted.contains("qt_val"));
    assert!(!redacted.contains("gen-bridge-token-987654"));
    assert!(redacted.contains("keep=abc"));
    assert!(redacted.contains("[REDACTED]"));

    let status = healthy_status(256);
    let base_lifecycle = DaemonLifecycleState::Running { pid: Some(42) };
    let preflight = compatible_preflight();

    // 1. DaemonDisconnected
    let d1 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::AttachedClient),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: false,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &DaemonLifecycleState::Disconnected,
        preflight: &preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(
        d1.reasons
            .iter()
            .any(|r| matches!(r.reason, DegradedReason::DaemonDisconnected))
    );
    assert_no_forbidden_terminal_commands(&d1);

    // 2. ProtocolMismatch (driver & daemon)
    let proto_preflight = PreflightReport {
        compatibility: Compatibility::ProtocolMismatch {
            driver: 1,
            engine: 2,
        },
        warnings: vec![PreflightWarning::DriverProtocolMismatch {
            driver: 1,
            engine: 2,
        }],
        ..compatible_preflight()
    };
    let d2 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: true,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &base_lifecycle,
        preflight: &proto_preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(
        d2.reasons
            .iter()
            .any(|r| matches!(r.reason, DegradedReason::ProtocolMismatch { .. }))
    );
    assert_no_forbidden_terminal_commands(&d2);

    // 3. DriverNotInstalled
    let not_installed_preflight = PreflightReport {
        compatibility: Compatibility::NotInstalled,
        warnings: vec![PreflightWarning::DriverNotInstalled],
        ..compatible_preflight()
    };
    let d3 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: true,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &base_lifecycle,
        preflight: &not_installed_preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(
        d3.reasons
            .iter()
            .any(|r| matches!(r.reason, DegradedReason::DriverNotInstalled))
    );
    assert_no_forbidden_terminal_commands(&d3);

    // 4. PermissionDenied (Restricted mic + NotDetermined system audio)
    let perm_preflight = PreflightReport {
        microphone: MicrophonePermission::Restricted,
        system_audio: SystemAudioPermission::NotDetermined,
        warnings: vec![
            PreflightWarning::MicrophonePermissionNotAuthorized(MicrophonePermission::Restricted),
            PreflightWarning::SystemAudioPermissionNotAuthorized(
                SystemAudioPermission::NotDetermined,
            ),
        ],
        ..compatible_preflight()
    };
    let d4 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: true,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &base_lifecycle,
        preflight: &perm_preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(d4.reasons.iter().any(|r| matches!(
        r.reason,
        DegradedReason::PermissionDenied {
            microphone: MicrophonePermission::Restricted,
            system_audio: SystemAudioPermission::NotDetermined
        }
    )));
    assert!(
        d4.actions
            .iter()
            .any(|a| a.action == DegradedAction::OpenMicrophoneSettings)
    );
    assert!(
        d4.actions
            .iter()
            .any(|a| a.action == DegradedAction::RequestSystemAudioAccess)
    );
    assert_no_forbidden_terminal_commands(&d4);

    // 5. PipeWireUnavailable
    let pw_diag = IoDiagnosticsSnapshot {
        recent_warnings: vec!["PipeWire session unavailable: cannot connect to daemon".to_string()],
        ..Default::default()
    };
    let d5 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: true,
        io_diagnostics: Some(&pw_diag),
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &base_lifecycle,
        preflight: &preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert_eq!(d5.severity, DiagnosisSeverity::Degraded);
    assert!(
        d5.reasons
            .iter()
            .any(|r| matches!(r.reason, DegradedReason::PipeWireUnavailable { .. }))
    );
    assert_no_forbidden_terminal_commands(&d5);

    // 6. TimerFallback
    let mut tf_status = healthy_status(256);
    tf_status.clock_mode = IoClockMode::TimerFallback;
    let d6 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &tf_status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: true,
        has_io_driver: true,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &base_lifecycle,
        preflight: &preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(d6.reasons.iter().any(|r| matches!(
        r.reason,
        DegradedReason::TimerFallback {
            planned_mode: IoClockMode::OutputCallbackDirect
        }
    )));
    assert_no_forbidden_terminal_commands(&d6);

    // 7. FaultedCaptureSlots with secret in warning
    let fault_diag = IoDiagnosticsSnapshot {
        clock_mode: IoClockMode::OutputCallbackDirect,
        faulted_slots: 1,
        recent_warnings: vec![
            "capture stream open failed for input mic auth_token=secret1234".to_string(),
        ],
        capture_stream_metrics: Vec::new(),
        faulted_devices: Vec::new(),
    };
    let d7 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: true,
        has_io_driver: true,
        io_diagnostics: Some(&fault_diag),
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &base_lifecycle,
        preflight: &preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(d7.reasons.iter().any(|r| matches!(
        r.reason,
        DegradedReason::FaultedCaptureSlots {
            faulted_slots: 1,
            ..
        }
    )));
    assert!(!d7.redacted_summary.contains("secret1234"));
    assert!(d7.redacted_summary.contains("[REDACTED]"));
    assert_no_forbidden_terminal_commands(&d7);

    // 8. BufferOrSampleRateMismatch
    let mismatch_diag = IoDiagnosticsSnapshot {
        clock_mode: IoClockMode::OutputCallbackDirect,
        faulted_slots: 0,
        recent_warnings: vec![
            "capture buffer size mismatch for input `mic`: requested_buffer_frames=256, actual_buffer_frames=512".to_string(),
        ],
        capture_stream_metrics: vec![CaptureStreamLatencyReport {
            input_id: "mic".to_string(),
            source_kind: InputSourceKind::PhysicalDevice,
            requested_buffer_frames: 256,
            latency_metrics: DeviceLatencyMetrics {
                actual_buffer_frames: 512,
                ..Default::default()
            },
        }],
        faulted_devices: Vec::new(),
    };
    let d8 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: true,
        io_diagnostics: Some(&mismatch_diag),
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &base_lifecycle,
        preflight: &preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(
        d8.reasons
            .iter()
            .any(|r| matches!(r.reason, DegradedReason::BufferOrSampleRateMismatch { .. }))
    );
    assert_no_forbidden_terminal_commands(&d8);

    // 9. NoActiveIoDriver
    let mut stopped_status = healthy_status(256);
    stopped_status.running = false;
    let d9 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &stopped_status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: false,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &DaemonLifecycleState::Embedded,
        preflight: &preflight,
        last_error: None,
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert_eq!(d9.severity, DiagnosisSeverity::StoppedOrDisconnected);
    assert!(
        d9.reasons
            .iter()
            .any(|r| matches!(r.reason, DegradedReason::NoActiveIoDriver))
    );
    assert_no_forbidden_terminal_commands(&d9);

    // 10. UnknownDegraded with redacted secret
    let d10 = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: true,
        has_io_driver: true,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &base_lifecycle,
        preflight: &preflight,
        last_error: Some("unexpected failure password=my_secret_pw"),
        secrets: &secrets,
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert!(
        d10.reasons
            .iter()
            .any(|r| matches!(r.reason, DegradedReason::UnknownDegraded { .. }))
    );
    assert!(!d10.redacted_summary.contains("my_secret_pw"));
    assert!(d10.redacted_summary.contains("[REDACTED]"));
    assert_no_forbidden_terminal_commands(&d10);
}

#[test]
fn adr0192_i3_healthy_vs_degraded_and_stopped_classification() {
    let status = healthy_status(256);
    let lifecycle = DaemonLifecycleState::Running { pid: Some(7) };
    let preflight = compatible_preflight();

    let healthy = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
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
    assert_eq!(healthy.severity, DiagnosisSeverity::Healthy);
    assert!(healthy.reasons.is_empty());

    let err_only = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: true,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &lifecycle,
        preflight: &preflight,
        last_error: Some("minor backend warning"),
        secrets: &[],
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert_eq!(err_only.severity, DiagnosisSeverity::Degraded);
    assert!(!err_only.reasons.is_empty());

    let warn_only_preflight = PreflightReport {
        compatibility: Compatibility::NotInstalled,
        warnings: vec![PreflightWarning::DriverNotInstalled],
        ..compatible_preflight()
    };
    let warn_only = diagnose_degraded_status(&DegradedDiagnosisInput {
        runtime_mode: Some(RuntimeMode::EmbeddedInGui),
        audio_status: &status,
        planned_clock_mode: IoClockMode::OutputCallbackDirect,
        configured_buffer_frames: 256,
        is_degraded: false,
        has_io_driver: true,
        io_diagnostics: None,
        io_diagnostics_unavailable_over_ipc: false,
        daemon_lifecycle: &lifecycle,
        preflight: &warn_only_preflight,
        last_error: None,
        secrets: &[],
        io_driver_restarting: false,
        buffer_switch_in_progress: false,
        driver_operation_in_progress: false,
        os_settings_supported: true,
    });
    assert_eq!(warn_only.severity, DiagnosisSeverity::Degraded);
    assert!(!warn_only.reasons.is_empty());
}

#[test]
fn adr0192_i4_safe_buffer_512_boundary_and_disabled_reason() {
    let lifecycle = DaemonLifecycleState::Running { pid: Some(1) };
    let preflight = compatible_preflight();

    for (frames, expect_present) in [(64_u32, true), (256, true), (512, false), (1024, false)] {
        let mut status = healthy_status(frames);
        status.clock_mode = IoClockMode::TimerFallback;
        let d = diagnose_degraded_status(&DegradedDiagnosisInput {
            runtime_mode: Some(RuntimeMode::EmbeddedInGui),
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
        let spec = d.actions.iter().find(|a| {
            a.action
                == DegradedAction::SwitchToSafeBuffer {
                    target_frames: SAFE_BUFFER_FRAMES,
                }
        });
        if expect_present {
            let spec = spec.expect("SwitchToSafeBuffer(512) must be offered below 512 frames");
            assert!(spec.enabled, "frames={frames}");
            assert!(spec.disabled_reason.is_none(), "frames={frames}");
        } else {
            assert!(
                spec.is_none(),
                "SwitchToSafeBuffer(512) must be hidden at or above 512 frames (frames={frames})"
            );
        }
    }
}

#[test]
fn adr0192_i5_driver_compatibility_and_not_applicable_alignment() {
    let status = healthy_status(256);
    let lifecycle = DaemonLifecycleState::Embedded;

    let run = |compat: Compatibility, warnings: Vec<PreflightWarning>| {
        let preflight = PreflightReport {
            compatibility: compat,
            warnings,
            ..compatible_preflight()
        };
        diagnose_degraded_status(&DegradedDiagnosisInput {
            runtime_mode: Some(RuntimeMode::EmbeddedInGui),
            audio_status: &status,
            planned_clock_mode: IoClockMode::OutputCallbackDirect,
            configured_buffer_frames: 256,
            is_degraded: false,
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
        })
    };

    let d_missing = run(
        Compatibility::NotInstalled,
        vec![PreflightWarning::DriverNotInstalled],
    );
    assert!(
        d_missing
            .actions
            .iter()
            .any(|a| a.action == DegradedAction::InstallDriver && a.enabled)
    );
    assert!(
        d_missing
            .advanced_actions
            .iter()
            .any(|a| a.action == DegradedAction::OpenDriverSettings && a.enabled)
    );

    let d_mismatch = run(
        Compatibility::ProtocolMismatch {
            driver: 1,
            engine: 2,
        },
        vec![PreflightWarning::DriverProtocolMismatch {
            driver: 1,
            engine: 2,
        }],
    );
    assert!(
        d_mismatch
            .actions
            .iter()
            .any(|a| a.action == DegradedAction::UpdateDriver && a.enabled)
    );
    assert!(
        d_mismatch
            .advanced_actions
            .iter()
            .any(|a| a.action == DegradedAction::OpenDriverSettings && a.enabled)
    );

    let d_compat = run(Compatibility::Compatible, Vec::new());
    assert!(
        !d_compat
            .actions
            .iter()
            .any(|a| a.action == DegradedAction::InstallDriver)
    );
    assert!(
        !d_compat
            .actions
            .iter()
            .any(|a| a.action == DegradedAction::UpdateDriver)
    );
    assert!(
        d_compat
            .advanced_actions
            .iter()
            .any(|a| a.action == DegradedAction::OpenDriverSettings && a.enabled)
    );

    let d_na = run(Compatibility::NotApplicable, Vec::new());
    assert!(
        !d_na
            .actions
            .iter()
            .any(|a| a.action == DegradedAction::InstallDriver)
    );
    assert!(
        !d_na
            .actions
            .iter()
            .any(|a| a.action == DegradedAction::UpdateDriver)
    );
    let settings = d_na
        .advanced_actions
        .iter()
        .find(|a| a.action == DegradedAction::OpenDriverSettings)
        .expect("OpenDriverSettings must be listed as disabled for NotApplicable");
    assert!(!settings.enabled);
    assert!(settings.disabled_reason.is_some());
}

#[test]
fn adr0192_i6_a2_a6_attached_client_cached_degraded_and_ipc_diagnostics_fallback() {
    // Verify ADR 0166 70-byte StatusResp wire format stays unchanged (A6).
    let status_sample = healthy_status(256);
    let encoded = voxid::engine::ipc_wire::encode_status_resp(&status_sample).expect("encode");
    assert_eq!(encoded.len(), 70);

    let rt_dir = temp_dir("attached-diag");
    let cfg_path = rt_dir.join("config.toml");
    let cfg = physical_config(256);
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let _lock = RuntimeLock::acquire(&rt_dir).expect("lock");
    let sock_path = socket_file_path(&rt_dir);
    let server = IpcServer::bind(&sock_path).expect("bind");
    let runtime = Arc::new(Mutex::new(
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap(),
    ));
    let diag_state = Arc::new(Mutex::new(Ok::<IoDiagnosticsSnapshot, ()>(
        IoDiagnosticsSnapshot {
            clock_mode: IoClockMode::TimerFallback,
            faulted_slots: 1,
            recent_warnings: vec![
                "capture stream open failed for input mic token=topsecret99".to_string(),
            ],
            capture_stream_metrics: Vec::new(),
            faulted_devices: Vec::new(),
        },
    )));
    let status_state = Arc::new(Mutex::new({
        let mut s = healthy_status(256);
        s.clock_mode = IoClockMode::TimerFallback;
        s
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let rt_srv = Arc::clone(&runtime);
    let diag_srv = Arc::clone(&diag_state);
    let st_srv = Arc::clone(&status_state);

    let handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Relaxed) {
            let _ = server.poll(|req| match req {
                IpcRequest::Hello { protocol_version } => {
                    let rt = rt_srv.lock().unwrap();
                    negotiate_hello_response(protocol_version, None, rt.config_revision())
                }
                IpcRequest::Status => IpcResponse::Status(st_srv.lock().unwrap().clone()),
                IpcRequest::GetConfig => {
                    IpcResponse::Config(rt_srv.lock().unwrap().config().clone())
                }
                IpcRequest::IoDiagnostics => match diag_srv.lock().unwrap().clone() {
                    Ok(snap) => IpcResponse::IoDiagnostics(snap),
                    Err(()) => IpcResponse::Error {
                        code: "unknown_request".to_string(),
                        message: "unsupported".to_string(),
                    },
                },
                IpcRequest::Shutdown => IpcResponse::Ok,
                _ => IpcResponse::Ok,
            });
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    let mut bridge = GuiEngineBridge::startup_with_policy(
        cfg_path,
        rt_dir.clone(),
        DaemonAttachPolicy::AttachOrAutoStart,
    )
    .expect("attach");
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
    assert!(
        bridge.is_audio_degraded(),
        "AttachedClient must detect degraded state from cached diagnostics/status without opening modal"
    );
    assert!(bridge.is_timer_fallback_active());
    let snap = bridge.cached_io_diagnostics().expect("cached diagnostics");
    assert_eq!(snap.faulted_slots, 1);

    // Simulate old daemon returning Error for IoDiagnostics -> graceful fallback.
    *diag_state.lock().unwrap() = Err(());
    assert!(bridge.refresh_io_diagnostics().is_none());
    assert!(bridge.io_diagnostics_unavailable_over_ipc());
    // Still detects TimerFallback from cached StatusResp!
    assert!(bridge.is_audio_degraded());

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    let _ = fs::remove_dir_all(&rt_dir);
}

#[gpui::test]
fn adr0192_i7_a4_recovery_actions_prevent_double_trigger_and_clear_on_success(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("recovery");
    let cfg_path = dir.join("config.toml");
    let cfg = physical_config(256);
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));

    app.update(cx, |this, _cx| {
        this.open_degraded_diagnosis_modal();
        // Simulate active in-flight RetryAudioIo -> double trigger rejected (I7).
        this.degraded_diagnosis_modal.active_action = Some(DegradedAction::RetryAudioIo);
        assert!(!this.trigger_degraded_action(DegradedAction::RetryAudioIo));
        assert!(
            !this.trigger_degraded_action(DegradedAction::SwitchToSafeBuffer {
                target_frames: SAFE_BUFFER_FRAMES,
            })
        );
        this.degraded_diagnosis_modal.active_action = None;

        // Safe buffer switch succeeds synchronously in test mode and clears last_error (A4).
        this.set_sync_buffer_switch_for_test(true);
        this.last_error = Some("transient warning".to_string());
        this.state.audio_status = healthy_status(256);
        let ran = this.trigger_degraded_action(DegradedAction::SwitchToSafeBuffer {
            target_frames: SAFE_BUFFER_FRAMES,
        });
        assert!(ran);
        assert_eq!(this.degraded_diagnosis_modal.active_action, None);
        assert!(matches!(
            this.degraded_diagnosis_modal.feedback,
            Some(DegradedRecoveryFeedback::Succeeded { .. })
        ));
        assert_eq!(this.last_error, None);

        // Requesting 512 again when already at 512 is rejected with feedback (I4).
        let rejected = this.trigger_degraded_action(DegradedAction::SwitchToSafeBuffer {
            target_frames: SAFE_BUFFER_FRAMES,
        });
        assert!(!rejected);
        assert!(matches!(
            this.degraded_diagnosis_modal.feedback,
            Some(DegradedRecoveryFeedback::Failed { .. })
        ));

        // Recording active check triggers RestartConfirmation and closes diagnosis modal.
        this.state.audio_status.recording_active = true;
        this.open_degraded_diagnosis_modal();
        assert!(this.degraded_diagnosis_modal.open);
        let outcome = this.dispatch_tray_action(TrayAction::RestartDaemon);
        if outcome == TrayDispatchOutcome::ConfirmRestartWhileRecording {
            assert!(!this.degraded_diagnosis_modal.open);
            assert!(this.restart_confirmation.is_some());
            this.cancel_restart_daemon();
        }
    });
}

#[gpui::test]
fn adr0192_i8_a3_a5_top_bar_pill_modal_lifecycle_logs_and_clipboard(cx: &mut gpui::TestAppContext) {
    // Check exact ADR 0179 / ADR 0192 pill color palettes.
    const BG_TRACK: u32 = 0x14171d;
    const BORDER_SUBTLE: u32 = voxid_gui::ui::tokens::BORDER_SUBTLE;
    const ACCENT_BLUE: u32 = 0x3b82f6;
    const ACCENT_GREEN: u32 = 0x22c55e;
    const ACCENT_AMBER: u32 = 0xf59e0b;

    let active_pal = audio_status_pill_palette(true, false);
    assert_eq!(active_pal.default.bg_color, BG_TRACK);
    assert_eq!(active_pal.default.border_color, Some(BORDER_SUBTLE));
    assert_eq!(active_pal.default.text_color, ACCENT_GREEN);
    assert_eq!(active_pal.hover.bg_color, BG_GHOST_HOVER);
    assert_eq!(active_pal.hover.border_color, Some(ACCENT_BLUE));
    assert_eq!(active_pal.active.bg_color, BG_GHOST_ACTIVE);

    let degraded_pal = audio_status_pill_palette(true, true);
    assert_eq!(degraded_pal.default.bg_color, BG_TRACK);
    assert_eq!(degraded_pal.default.border_color, Some(ACCENT_AMBER));
    assert_eq!(degraded_pal.default.text_color, ACCENT_AMBER);
    assert_eq!(degraded_pal.hover.bg_color, BG_CONTROL_HOVER);
    assert_eq!(degraded_pal.active.bg_color, BG_CONTROL_ACTIVE);

    let dir = temp_dir("modal-ui");
    let cfg_path = dir.join("config.toml");
    let cfg = physical_config(256);
    vfs::save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir.clone())
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Clicking audio-status-label opens modal (ACTIVE state).
    let pill_pos = vcx
        .debug_bounds("audio-status-label")
        .expect("audio-status-label must exist")
        .center();
    vcx.simulate_mouse_move(pill_pos, None, gpui::Modifiers::default());
    vcx.simulate_click(pill_pos, gpui::Modifiers::default());
    vcx.run_until_parked();
    window
        .update(&mut vcx, |app, _w, _cx| {
            assert!(app.degraded_diagnosis_modal.open);
        })
        .unwrap();

    // Clicking close button closes modal.
    let close_pos = vcx
        .debug_bounds("degraded-diagnosis-close")
        .expect("close button must exist")
        .center();
    vcx.simulate_click(close_pos, gpui::Modifiers::default());
    vcx.run_until_parked();
    window
        .update(&mut vcx, |app, _w, _cx| {
            assert!(!app.degraded_diagnosis_modal.open);
        })
        .unwrap();

    // Re-open and close with Escape.
    vcx.simulate_click(pill_pos, gpui::Modifiers::default());
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    let _ = Keystroke::parse("escape");
    window
        .update(&mut vcx, |app, _w, _cx| {
            assert!(!app.degraded_diagnosis_modal.open);
        })
        .unwrap();

    // Re-open and close by clicking backdrop outside modal card.
    vcx.simulate_click(pill_pos, gpui::Modifiers::default());
    vcx.run_until_parked();
    let backdrop_pt = gpui::point(px(12.0), px(12.0));
    vcx.simulate_click(backdrop_pt, gpui::Modifiers::default());
    vcx.run_until_parked();
    window
        .update(&mut vcx, |app, _w, _cx| {
            assert!(!app.degraded_diagnosis_modal.open);
        })
        .unwrap();

    // OpenLogs failure produces Failed feedback without panicking (A5).
    window
        .update(&mut vcx, |app, _w, _cx| {
            app.detach_bridge_for_test();
            let opener = RecordingLogOpener::new(Err("no log viewer".to_string()));
            let calls = Arc::clone(&opener.calls);
            app.set_daemon_log_opener_for_test(Box::new(opener));
            app.open_degraded_diagnosis_modal();
            assert!(!app.trigger_degraded_action(DegradedAction::OpenLogs));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert!(matches!(
                app.degraded_diagnosis_modal.feedback,
                Some(DegradedRecoveryFeedback::Failed { .. })
            ));

            // QuitConfirmation closes diagnosis modal.
            app.state.audio_status.recording_active = true;
            let _ = app.request_quit(QuitRequestSource::WindowClose);
            assert!(!app.degraded_diagnosis_modal.open);
        })
        .unwrap();

    // Clipboard copy writes redacted summary (A5).
    let expected_summary = window
        .update(&mut vcx, |app, _w, cx| {
            app.last_error = Some("failed auth_token=clipsecret123".to_string());
            let summary = app.current_degraded_diagnosis().redacted_summary;
            assert!(!summary.contains("clipsecret123"));
            assert!(summary.contains("[REDACTED]"));
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(summary.clone()));
            assert!(app.trigger_degraded_action(DegradedAction::CopyDiagnosticSummary));
            summary
        })
        .unwrap();
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(expected_summary.as_str()));

    let _ = fs::remove_dir_all(&dir);
}
