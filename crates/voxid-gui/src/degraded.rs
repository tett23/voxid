//! Pure, GPUI-independent diagnosis model and recovery action planner for
//! `DEGRADED`, `STOPPED`, and `ACTIVE` audio status inspection (ADR 0192).

use std::collections::VecDeque;

use voxid::driver::{
    Compatibility, MicrophonePermission, PreflightReport, PreflightWarning, SystemAudioPermission,
};
use voxid::engine::{IoDiagnosticsSnapshot, RuntimeMode};
use voxid::ui_state::{AudioEngineStatus, IoClockMode};

use crate::tray::DaemonLifecycleState;

/// Safe fallback buffer size offered as a one-click recovery action (ADR 0192).
pub const SAFE_BUFFER_FRAMES: u32 = 512;

/// Maximum number of recent I/O warnings retained in memory (ADR 0192).
pub const MAX_RECENT_IO_WARNINGS: usize = 32;

/// High-level severity classification for the top-bar status diagnosis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosisSeverity {
    Healthy,
    Degraded,
    StoppedOrDisconnected,
}

/// Structured cause of a degraded or stopped audio state (ADR 0192).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedReason {
    TimerFallback {
        planned_mode: IoClockMode,
    },
    FaultedCaptureSlots {
        faulted_slots: u32,
        details: Vec<String>,
    },
    NoActiveIoDriver,
    DaemonDisconnected,
    ProtocolMismatch {
        details: String,
    },
    DriverNotInstalled,
    PermissionDenied {
        microphone: MicrophonePermission,
        system_audio: SystemAudioPermission,
    },
    PipeWireUnavailable {
        reason: String,
    },
    BufferOrSampleRateMismatch {
        configured_buffer_frames: u32,
        actual_buffer_frames: u32,
        warnings: Vec<String>,
    },
    UnknownDegraded {
        summary: String,
    },
}

/// One-click recovery or inspection action presented in the diagnosis modal (ADR 0192).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DegradedAction {
    RetryAudioIo,
    RestartDaemon,
    SwitchToSafeBuffer { target_frames: u32 },
    InstallDriver,
    UpdateDriver,
    OpenDriverSettings,
    RequestMicrophoneAccess,
    OpenMicrophoneSettings,
    RequestSystemAudioAccess,
    OpenSystemAudioSettings,
    OpenLogs,
    CopyDiagnosticSummary,
}

/// User-facing explanation paired with a structured [`DegradedReason`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedReasonEntry {
    pub reason: DegradedReason,
    pub title: String,
    pub explanation: String,
}

/// Display and enablement specification for a [`DegradedAction`] button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedActionSpec {
    pub action: DegradedAction,
    pub label: &'static str,
    pub is_primary: bool,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

/// Complete diagnosis result rendered by the modal and copied to the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedDiagnosis {
    pub severity: DiagnosisSeverity,
    pub headline: String,
    pub summary_line: String,
    pub reasons: Vec<DegradedReasonEntry>,
    pub actions: Vec<DegradedActionSpec>,
    pub details_limited_over_ipc: bool,
    pub redacted_summary: String,
}

/// Pure input snapshot passed to [`diagnose_degraded_status`].
#[derive(Debug, Clone)]
pub struct DegradedDiagnosisInput<'a> {
    pub runtime_mode: Option<RuntimeMode>,
    pub audio_status: &'a AudioEngineStatus,
    pub planned_clock_mode: IoClockMode,
    pub configured_buffer_frames: u32,
    pub is_degraded: bool,
    pub has_io_driver: bool,
    pub io_diagnostics: Option<&'a IoDiagnosticsSnapshot>,
    pub io_diagnostics_unavailable_over_ipc: bool,
    pub daemon_lifecycle: &'a DaemonLifecycleState,
    pub preflight: &'a PreflightReport,
    pub last_error: Option<&'a str>,
    pub secrets: &'a [String],
    pub io_driver_restarting: bool,
    pub buffer_switch_in_progress: bool,
    pub driver_operation_in_progress: bool,
}

/// Appends an I/O warning to `buf`, evicting the oldest entry past [`MAX_RECENT_IO_WARNINGS`].
pub fn push_recent_io_warning(buf: &mut VecDeque<String>, warning: String) {
    if buf.len() >= MAX_RECENT_IO_WARNINGS {
        buf.pop_front();
    }
    buf.push_back(warning);
}

/// Redacts registered secrets and structured auth/password/token values from diagnostic text,
/// delegating directly to [`voxid::diagnostics::redact_log_message`] (ADR 0182, ADR 0192).
#[must_use]
pub fn redact_diagnostic_text(text: &str, secrets: &[String]) -> String {
    voxid::diagnostics::redact_log_message(text, secrets)
}

/// Classifies the current audio status, warnings, preflight report, and daemon lifecycle into
/// a user-facing diagnosis and prioritized terminal-free recovery actions (ADR 0192).
#[must_use]
pub fn diagnose_degraded_status(input: &DegradedDiagnosisInput<'_>) -> DegradedDiagnosis {
    let secrets = input.secrets;
    let redact = |s: &str| redact_diagnostic_text(s, secrets);

    let raw_warnings: Vec<&str> = input
        .io_diagnostics
        .map(|d| d.recent_warnings.iter().map(String::as_str).collect())
        .unwrap_or_default();

    let mut reasons = Vec::new();
    let mut has_timer_fallback = false;
    let mut has_faulted_capture = false;
    let mut has_buffer_or_rate_mismatch = false;

    // 1. DaemonDisconnected
    let attached_disconnected = input.runtime_mode == Some(RuntimeMode::AttachedClient)
        && (matches!(input.daemon_lifecycle, DaemonLifecycleState::Disconnected)
            || (!input.audio_status.running
                && !matches!(
                    input.daemon_lifecycle,
                    DaemonLifecycleState::Restarting | DaemonLifecycleState::Error { .. }
                )));
    if attached_disconnected {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::DaemonDisconnected,
            title: "Background Daemon Disconnected".to_string(),
            explanation: "The connection to the background audio daemon was lost. Restart the daemon to restore audio processing.".to_string(),
        });
    }

    // 2. ProtocolMismatch (daemon error or driver compatibility)
    let daemon_proto_err = match input.daemon_lifecycle {
        DaemonLifecycleState::Error { message } if is_protocol_mismatch_text(message) => {
            Some(redact(message))
        }
        _ => None,
    };
    let driver_proto_mismatch = match input.preflight.compatibility {
        Compatibility::ProtocolMismatch { driver, engine } => Some(format!(
            "Virtual audio driver protocol version {driver} does not match app engine version {engine}."
        )),
        _ => input.preflight.warnings.iter().find_map(|w| match w {
            PreflightWarning::DriverProtocolMismatch { driver, engine } => Some(format!(
                "Virtual audio driver protocol version {driver} does not match app engine version {engine}."
            )),
            _ => None,
        }),
    };
    if let Some(details) = daemon_proto_err.or(driver_proto_mismatch) {
        let explanation = if input.preflight.compatibility != Compatibility::Compatible
            && matches!(
                input.preflight.compatibility,
                Compatibility::ProtocolMismatch { .. }
            ) {
            "The virtual audio driver version does not match this version of Voxid. Update the driver from the app to restore virtual devices.".to_string()
        } else {
            "The background audio daemon or virtual driver version does not match this version of Voxid. Update the driver or restart the daemon.".to_string()
        };
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::ProtocolMismatch { details },
            title: "Version or Protocol Mismatch".to_string(),
            explanation,
        });
    }

    // 3. DriverNotInstalled
    let driver_not_installed = input.preflight.compatibility == Compatibility::NotInstalled
        || input
            .preflight
            .warnings
            .iter()
            .any(|w| matches!(w, PreflightWarning::DriverNotInstalled));
    if driver_not_installed {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::DriverNotInstalled,
            title: "Virtual Audio Driver Not Installed".to_string(),
            explanation: "The virtual audio driver is not installed, so virtual audio devices are unavailable. Use Install Driver below to set it up.".to_string(),
        });
    }

    // 4. PermissionDenied (microphone / system audio)
    let (mic_perm, sys_perm, has_permission_issue) = resolve_permission_issue(input.preflight);
    if has_permission_issue {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::PermissionDenied {
                microphone: mic_perm,
                system_audio: sys_perm,
            },
            title: "Audio Permissions Required".to_string(),
            explanation: format_permission_explanation(mic_perm, sys_perm),
        });
    }

    // 5. PipeWireUnavailable (ADR 0190)
    let pipewire_reason = input
        .preflight
        .warnings
        .iter()
        .find_map(|w| match w {
            PreflightWarning::PipeWireUnavailable { reason } => Some(reason.clone()),
            _ => None,
        })
        .or_else(|| extract_pipewire_unavailable_reason(&raw_warnings, input.last_error));
    if let Some(reason) = pipewire_reason {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::PipeWireUnavailable {
                reason: redact(&reason),
            },
            title: "PipeWire Session Unavailable".to_string(),
            explanation: "Cannot connect to the PipeWire audio session, so virtual devices are operating in app-only mode.".to_string(),
        });
    }

    // 6. TimerFallback
    let effective_clock_mode = if input.audio_status.clock_mode == IoClockMode::TimerFallback
        || input
            .io_diagnostics
            .is_some_and(|d| d.clock_mode == IoClockMode::TimerFallback)
    {
        IoClockMode::TimerFallback
    } else {
        input.audio_status.clock_mode
    };
    if input.audio_status.running
        && effective_clock_mode == IoClockMode::TimerFallback
        && input.planned_clock_mode != IoClockMode::TimerFallback
    {
        has_timer_fallback = true;
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::TimerFallback {
                planned_mode: input.planned_clock_mode,
            },
            title: "Software Timer Fallback Active".to_string(),
            explanation: "The physical output device could not be opened, so audio is running on a software timer. Latency and dropouts may increase.".to_string(),
        });
    }

    // 7. FaultedCaptureSlots
    let faulted_slots = input.io_diagnostics.map_or(0, |d| d.faulted_slots);
    let capture_open_warnings: Vec<String> = collect_matching_warnings(
        &raw_warnings,
        input.last_error,
        is_capture_open_failed_text,
        &redact,
    );
    if faulted_slots > 0 || !capture_open_warnings.is_empty() {
        has_faulted_capture = true;
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::FaultedCaptureSlots {
                faulted_slots,
                details: capture_open_warnings,
            },
            title: "Audio Capture Slot Faulted".to_string(),
            explanation: "One or more audio input or system audio capture streams failed to start. Retry audio I/O or switch to a safer buffer size.".to_string(),
        });
    }

    // 8. BufferOrSampleRateMismatch
    let configured_buf = input.configured_buffer_frames;
    let status_actual_buf = input.audio_status.latency_metrics.actual_buffer_frames;
    let mut mismatch_warnings = collect_matching_warnings(
        &raw_warnings,
        input.last_error,
        is_buffer_or_rate_mismatch_text,
        &redact,
    );
    let capture_mismatch_actual = input.io_diagnostics.and_then(|d| {
        d.capture_stream_metrics.iter().find_map(|m| {
            let actual = m.latency_metrics.actual_buffer_frames;
            (actual > 0 && actual != m.requested_buffer_frames).then_some(actual)
        })
    });
    let actual_buf = if status_actual_buf > 0 && status_actual_buf != configured_buf {
        status_actual_buf
    } else if let Some(cap_buf) = capture_mismatch_actual {
        cap_buf
    } else {
        status_actual_buf
    };
    let has_metric_mismatch = (status_actual_buf > 0 && status_actual_buf != configured_buf)
        || capture_mismatch_actual.is_some();
    if has_metric_mismatch || !mismatch_warnings.is_empty() {
        if has_metric_mismatch && mismatch_warnings.is_empty() {
            mismatch_warnings.push(format!(
                "Configured buffer is {configured_buf} frames, actual hardware buffer is {actual_buf} frames."
            ));
        }
        has_buffer_or_rate_mismatch = true;
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::BufferOrSampleRateMismatch {
                configured_buffer_frames: configured_buf,
                actual_buffer_frames: actual_buf,
                warnings: mismatch_warnings,
            },
            title: "Buffer Size or Sample Rate Mismatch".to_string(),
            explanation: "The hardware buffer size or sample rate does not match your current setting. Switching to 512 frames or retrying audio I/O can help stabilize playback.".to_string(),
        });
    }

    // 9. NoActiveIoDriver
    if input.runtime_mode == Some(RuntimeMode::EmbeddedInGui)
        && !input.audio_status.running
        && !input.has_io_driver
        && !input.io_driver_restarting
        && !input.buffer_switch_in_progress
    {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::NoActiveIoDriver,
            title: "Audio I/O Driver Stopped".to_string(),
            explanation:
                "The audio input/output driver is currently stopped. Retry audio I/O to restart it."
                    .to_string(),
        });
    }

    // 10. UnknownDegraded fallback (ensures I3 holds whenever any error/degraded flag is set)
    let has_daemon_error = matches!(input.daemon_lifecycle, DaemonLifecycleState::Error { .. });
    let has_any_issue_signal = input.is_degraded
        || !input.audio_status.running
        || !input.preflight.warnings.is_empty()
        || input.last_error.is_some()
        || has_daemon_error;
    if reasons.is_empty() && has_any_issue_signal {
        let raw_summary = input
            .last_error
            .or(match input.daemon_lifecycle {
                DaemonLifecycleState::Error { message } => Some(message.as_str()),
                _ => None,
            })
            .or_else(|| raw_warnings.last().copied())
            .unwrap_or("A non-fatal audio engine warning was reported.");
        let redacted_summary_text = redact(raw_summary);
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::UnknownDegraded {
                summary: redacted_summary_text.clone(),
            },
            title: "Audio Engine Warning".to_string(),
            explanation: redacted_summary_text,
        });
    }

    let severity = if !input.audio_status.running
        || matches!(input.daemon_lifecycle, DaemonLifecycleState::Disconnected)
    {
        DiagnosisSeverity::StoppedOrDisconnected
    } else if !reasons.is_empty() || has_any_issue_signal {
        DiagnosisSeverity::Degraded
    } else {
        DiagnosisSeverity::Healthy
    };

    let (headline, summary_line) = match severity {
        DiagnosisSeverity::Healthy => (
            "Audio Engine Healthy".to_string(),
            format!(
                "Running in {:?} mode at {} Hz ({} frames configured).",
                input.audio_status.clock_mode,
                input.audio_status.sample_rate_hz,
                input.configured_buffer_frames
            ),
        ),
        DiagnosisSeverity::Degraded => (
            "Audio Status: Degraded".to_string(),
            if reasons.len() == 1 {
                reasons[0].title.clone()
            } else {
                format!("{} issues detected affecting audio I/O.", reasons.len())
            },
        ),
        DiagnosisSeverity::StoppedOrDisconnected => (
            "Audio Status: Stopped".to_string(),
            if reasons.len() == 1 {
                reasons[0].title.clone()
            } else {
                "Audio processing is currently stopped or disconnected.".to_string()
            },
        ),
    };

    let actions = build_actions(
        input,
        severity,
        has_timer_fallback || has_faulted_capture || has_buffer_or_rate_mismatch,
        has_permission_issue,
        mic_perm,
        sys_perm,
    );

    let redacted_summary = build_redacted_summary(
        input,
        severity,
        &headline,
        &summary_line,
        &reasons,
        &raw_warnings,
        &redact,
    );

    DegradedDiagnosis {
        severity,
        headline,
        summary_line,
        reasons,
        actions,
        details_limited_over_ipc: input.io_diagnostics_unavailable_over_ipc,
        redacted_summary,
    }
}

fn is_protocol_mismatch_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("protocol mismatch")
        || lower.contains("protocol version")
        || lower.contains("version mismatch")
}

fn is_capture_open_failed_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("capture stream open failed")
}

fn is_buffer_or_rate_mismatch_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("capture buffer size mismatch")
        || lower.contains("runs shorter cycle than output")
        || lower.contains("capture_block_policy")
        || lower.contains("sample rate mismatch")
        || lower.contains("sample_rate mismatch")
        || lower.contains("outputcallbackdirect")
}

fn extract_pipewire_unavailable_reason(
    recent_warnings: &[&str],
    last_error: Option<&str>,
) -> Option<String> {
    let matches_pipewire = |text: &str| {
        let lower = text.to_ascii_lowercase();
        lower.contains("pipewire")
            && (lower.contains("unavailable")
                || lower.contains("cannot connect")
                || lower.contains("failed to connect"))
    };
    recent_warnings
        .iter()
        .copied()
        .chain(last_error)
        .find(|text| matches_pipewire(text))
        .map(str::to_string)
}

fn collect_matching_warnings(
    recent_warnings: &[&str],
    last_error: Option<&str>,
    predicate: impl Fn(&str) -> bool,
    redact: &impl Fn(&str) -> String,
) -> Vec<String> {
    let mut out = Vec::new();
    for text in recent_warnings.iter().copied().chain(last_error) {
        for segment in text.split(" | ") {
            if predicate(segment) {
                let redacted = redact(segment.trim());
                if !out.contains(&redacted) {
                    out.push(redacted);
                }
            }
        }
    }
    out
}

fn resolve_permission_issue(
    preflight: &PreflightReport,
) -> (MicrophonePermission, SystemAudioPermission, bool) {
    let mut mic = preflight.microphone;
    let mut sys = preflight.system_audio;
    for warning in &preflight.warnings {
        match warning {
            PreflightWarning::MicrophonePermissionNotAuthorized(perm) => mic = *perm,
            PreflightWarning::SystemAudioPermissionNotAuthorized(perm) => sys = *perm,
            _ => {}
        }
    }
    let mic_issue = matches!(
        mic,
        MicrophonePermission::Denied
            | MicrophonePermission::Restricted
            | MicrophonePermission::NotDetermined
    );
    let sys_issue = matches!(
        sys,
        SystemAudioPermission::Denied | SystemAudioPermission::NotDetermined
    );
    (mic, sys, mic_issue || sys_issue)
}

fn format_permission_explanation(
    microphone: MicrophonePermission,
    system_audio: SystemAudioPermission,
) -> String {
    let mic_issue = matches!(
        microphone,
        MicrophonePermission::Denied
            | MicrophonePermission::Restricted
            | MicrophonePermission::NotDetermined
    );
    let sys_issue = matches!(
        system_audio,
        SystemAudioPermission::Denied | SystemAudioPermission::NotDetermined
    );
    match (mic_issue, sys_issue) {
        (true, true) => "Microphone and system audio recording permissions are not authorized. Grant access below or open System Settings.".to_string(),
        (true, false) => "Microphone permission is not authorized. Grant access below or open System Settings.".to_string(),
        (false, true) => "System audio recording permission is not authorized. Grant access below or open System Settings.".to_string(),
        (false, false) => "Audio permissions need review in System Settings.".to_string(),
    }
}

fn build_actions(
    input: &DegradedDiagnosisInput<'_>,
    severity: DiagnosisSeverity,
    suggest_safe_buffer: bool,
    has_permission_issue: bool,
    mic_perm: MicrophonePermission,
    sys_perm: SystemAudioPermission,
) -> Vec<DegradedActionSpec> {
    let mut actions = Vec::new();
    let restart_busy = input.io_driver_restarting || input.buffer_switch_in_progress;

    // Primary recovery action when not healthy.
    if severity != DiagnosisSeverity::Healthy {
        if input.runtime_mode == Some(RuntimeMode::AttachedClient) {
            let can_restart = input
                .daemon_lifecycle
                .can_restart(RuntimeMode::AttachedClient);
            let (enabled, disabled_reason) = if restart_busy {
                (
                    false,
                    Some("An audio recovery or buffer switch is already in progress.".to_string()),
                )
            } else if !can_restart {
                (
                    false,
                    Some("Daemon restart is currently unavailable.".to_string()),
                )
            } else {
                (true, None)
            };
            actions.push(DegradedActionSpec {
                action: DegradedAction::RestartDaemon,
                label: "Restart Daemon",
                is_primary: true,
                enabled,
                disabled_reason,
            });
        } else {
            let (enabled, disabled_reason) = if restart_busy {
                (
                    false,
                    Some("An audio recovery or buffer switch is already in progress.".to_string()),
                )
            } else {
                (true, None)
            };
            actions.push(DegradedActionSpec {
                action: DegradedAction::RetryAudioIo,
                label: "Retry Audio I/O",
                is_primary: true,
                enabled,
                disabled_reason,
            });
        }
    }

    // Safe buffer action (I4).
    if suggest_safe_buffer {
        let (enabled, disabled_reason) = if input.configured_buffer_frames >= SAFE_BUFFER_FRAMES {
            (
                false,
                Some(
                    "Already using 512 frames (or larger); switching to 512 frames is unnecessary."
                        .to_string(),
                ),
            )
        } else if input.buffer_switch_in_progress {
            (
                false,
                Some("Buffer size switch is already in progress.".to_string()),
            )
        } else if input.io_driver_restarting {
            (
                false,
                Some("Audio I/O restart is already in progress.".to_string()),
            )
        } else {
            (true, None)
        };
        actions.push(DegradedActionSpec {
            action: DegradedAction::SwitchToSafeBuffer {
                target_frames: SAFE_BUFFER_FRAMES,
            },
            label: "Switch to Safe Buffer (512)",
            is_primary: false,
            enabled,
            disabled_reason,
        });
    }

    // Driver compatibility actions (I5).
    match input.preflight.compatibility {
        Compatibility::NotApplicable => {
            actions.push(DegradedActionSpec {
                action: DegradedAction::OpenDriverSettings,
                label: "Open Driver Settings",
                is_primary: false,
                enabled: false,
                disabled_reason: Some(
                    "No separate system driver is required on this platform.".to_string(),
                ),
            });
        }
        Compatibility::NotInstalled => {
            let (enabled, disabled_reason) = if input.driver_operation_in_progress {
                (
                    false,
                    Some("A driver operation is already in progress.".to_string()),
                )
            } else {
                (true, None)
            };
            actions.push(DegradedActionSpec {
                action: DegradedAction::InstallDriver,
                label: "Install Driver",
                is_primary: false,
                enabled,
                disabled_reason,
            });
            actions.push(DegradedActionSpec {
                action: DegradedAction::OpenDriverSettings,
                label: "Open Driver Settings",
                is_primary: false,
                enabled: true,
                disabled_reason: None,
            });
        }
        Compatibility::ProtocolMismatch { .. } => {
            let (enabled, disabled_reason) = if input.driver_operation_in_progress {
                (
                    false,
                    Some("A driver operation is already in progress.".to_string()),
                )
            } else {
                (true, None)
            };
            actions.push(DegradedActionSpec {
                action: DegradedAction::UpdateDriver,
                label: "Update Driver",
                is_primary: false,
                enabled,
                disabled_reason,
            });
            actions.push(DegradedActionSpec {
                action: DegradedAction::OpenDriverSettings,
                label: "Open Driver Settings",
                is_primary: false,
                enabled: true,
                disabled_reason: None,
            });
        }
        Compatibility::Compatible => {
            actions.push(DegradedActionSpec {
                action: DegradedAction::OpenDriverSettings,
                label: "Open Driver Settings",
                is_primary: false,
                enabled: true,
                disabled_reason: None,
            });
        }
    }

    // TCC permission actions.
    if has_permission_issue {
        match mic_perm {
            MicrophonePermission::NotDetermined => actions.push(DegradedActionSpec {
                action: DegradedAction::RequestMicrophoneAccess,
                label: "Request Access",
                is_primary: false,
                enabled: true,
                disabled_reason: None,
            }),
            MicrophonePermission::Denied | MicrophonePermission::Restricted => {
                actions.push(DegradedActionSpec {
                    action: DegradedAction::OpenMicrophoneSettings,
                    label: "Open System Settings",
                    is_primary: false,
                    enabled: true,
                    disabled_reason: None,
                })
            }
            MicrophonePermission::Authorized | MicrophonePermission::NotApplicable => {}
        }
        match sys_perm {
            SystemAudioPermission::NotDetermined => actions.push(DegradedActionSpec {
                action: DegradedAction::RequestSystemAudioAccess,
                label: "Request Access",
                is_primary: false,
                enabled: true,
                disabled_reason: None,
            }),
            SystemAudioPermission::Denied => actions.push(DegradedActionSpec {
                action: DegradedAction::OpenSystemAudioSettings,
                label: "Open System Settings",
                is_primary: false,
                enabled: true,
                disabled_reason: None,
            }),
            SystemAudioPermission::Authorized | SystemAudioPermission::NotApplicable => {}
        }
    }

    // Logs & clipboard summary actions (always listed).
    let (logs_enabled, logs_disabled_reason) =
        if input.runtime_mode == Some(RuntimeMode::WasmInProcess) {
            (
                false,
                Some("Diagnostic log files are not available in browser mode.".to_string()),
            )
        } else {
            (true, None)
        };
    actions.push(DegradedActionSpec {
        action: DegradedAction::OpenLogs,
        label: "Open Logs",
        is_primary: false,
        enabled: logs_enabled,
        disabled_reason: logs_disabled_reason,
    });
    actions.push(DegradedActionSpec {
        action: DegradedAction::CopyDiagnosticSummary,
        label: "Copy Diagnostic Summary",
        is_primary: false,
        enabled: true,
        disabled_reason: None,
    });

    actions
}

fn build_redacted_summary(
    input: &DegradedDiagnosisInput<'_>,
    severity: DiagnosisSeverity,
    headline: &str,
    summary_line: &str,
    reasons: &[DegradedReasonEntry],
    raw_warnings: &[&str],
    redact: &impl Fn(&str) -> String,
) -> String {
    let mut lines = Vec::new();
    lines.push(format!("{headline} ({severity:?})"));
    lines.push(summary_line.to_string());
    lines.push(format!(
        "mode={:?} running={} clock_mode={:?} planned_clock_mode={:?} sample_rate_hz={} configured_buffer_frames={} actual_buffer_frames={}",
        input.runtime_mode,
        input.audio_status.running,
        input.audio_status.clock_mode,
        input.planned_clock_mode,
        input.audio_status.sample_rate_hz,
        input.configured_buffer_frames,
        input.audio_status.latency_metrics.actual_buffer_frames,
    ));
    if input.io_diagnostics_unavailable_over_ipc {
        lines.push(
            "note: detailed I/O diagnostics are unavailable from the current daemon over IPC."
                .to_string(),
        );
    }
    if let Some(diag) = input.io_diagnostics {
        lines.push(format!(
            "io_diagnostics: clock_mode={:?} faulted_slots={} capture_streams={}",
            diag.clock_mode,
            diag.faulted_slots,
            diag.capture_stream_metrics.len()
        ));
    }
    if !reasons.is_empty() {
        lines.push("reasons:".to_string());
        for entry in reasons {
            lines.push(format!("- {}: {}", entry.title, entry.explanation));
        }
    }
    if let Some(err) = input.last_error {
        lines.push(format!("last_error: {}", redact(err)));
    }
    if !raw_warnings.is_empty() {
        lines.push("recent_warnings:".to_string());
        for w in raw_warnings {
            lines.push(format!("- {}", redact(w)));
        }
    }
    redact(&lines.join("\n"))
}
