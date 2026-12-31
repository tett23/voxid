//! Pure, GPUI-independent diagnosis model and recovery action planner for
//! `DEGRADED`, `STOPPED`, and `ACTIVE` audio status inspection (ADR 0192, ADR 0197).

use voxid::driver::{
    Compatibility, MicrophonePermission, PreflightReport, PreflightWarning, SystemAudioPermission,
};
use voxid::engine::{
    FaultReasonKind, FaultedDeviceDirection, FaultedDeviceEntry, FaultedSourceKind,
    IoDiagnosticsSnapshot, IoState, RECORDING_CLOSED_TEXT, RuntimeMode,
};
use voxid::ui_state::{AudioEngineStatus, IoClockMode};

use crate::tray::DaemonLifecycleState;

/// Safe fallback buffer size offered as a one-click recovery action (ADR 0192, ADR 0197).
pub const SAFE_BUFFER_FRAMES: u32 = 512;

/// Recent I/O warning ring shared with the headless engine host (ADR 0192).
pub use voxid::diagnostics::{MAX_RECENT_IO_WARNINGS, push_recent_io_warning};

/// High-level severity classification for the top-bar status diagnosis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosisSeverity {
    Healthy,
    Degraded,
    StoppedOrDisconnected,
}

/// Why a daemon that is still starting does not answer, and what to do (root ADR 0260).
pub(crate) const DAEMON_STARTING_EXPLANATION: &str = "The audio service is still starting and does not answer yet. This can take a minute on a busy computer, or longer if the system is asking for a permission. Wait for it to finish.";

/// Structured cause of a degraded or stopped audio state (ADR 0192, ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedReason {
    TimerFallback {
        planned_mode: IoClockMode,
    },
    FaultedCaptureSlots {
        faulted_slots: u32,
        details: Vec<String>,
    },
    DaemonDisconnected,
    /// root ADR 0243
    DaemonNotResponding,
    DaemonStarting,
    /// The daemon answers, but lost its audio (root ADR 0289).
    AudioStopped {
        state: IoState,
    },
    /// The loss of the audio has closed a recording (root ADR 0289).
    RecordingClosed,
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

/// One-click recovery or inspection action presented in the diagnosis modal (ADR 0192, ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DegradedAction {
    TurnOffChannel {
        device_id: String,
        direction: FaultedDeviceDirection,
        display_name: String,
    },
    ChooseAnotherDevice {
        device_id: String,
        source_kind: FaultedSourceKind,
        direction: FaultedDeviceDirection,
    },
    ChooseAudioFile {
        source_id: String,
        source_kind: FaultedSourceKind,
    },
    /// Removes the track or the pad of a missing file, but not the file (root ADR 0261).
    RemoveAudioFile {
        source_id: String,
        source_kind: FaultedSourceKind,
    },
    /// Takes the moved files that were found (root ADR 0261).
    UseFoundFiles,
    RetryAudioIo,
    RestartDaemon,
    SwitchToSafeBuffer {
        target_frames: u32,
    },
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
    pub label: String,
    pub is_primary: bool,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
}

/// Plain-language title, explanation, and redacted technical detail for a single faulted entry (ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanFaultDescription {
    pub title: String,
    pub explanation: String,
    pub technical_detail: String,
}

/// Per-device or per-file fault card rendered in the main diagnosis view (ADR 0197).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaultedDeviceCard {
    pub entry: FaultedDeviceEntry,
    pub friendly_title: String,
    pub friendly_explanation: String,
    pub technical_detail: String,
    pub actions: Vec<DegradedActionSpec>,
}

impl FaultedDeviceCard {
    /// Shows that another file loads in place of the faulted one. The actions stay, so that the
    /// user can choose again (root ADR 0263).
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn show_loading(&mut self) {
        self.friendly_title.clone_from(&self.entry.display_name);
        self.friendly_explanation = "Loading...".to_string();
        self.technical_detail.clear();
    }
}

/// Complete diagnosis result rendered by the modal and copied to the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DegradedDiagnosis {
    pub severity: DiagnosisSeverity,
    pub headline: String,
    pub summary_line: String,
    pub device_cards: Vec<FaultedDeviceCard>,
    pub reasons: Vec<DegradedReasonEntry>,
    pub actions: Vec<DegradedActionSpec>,
    pub advanced_actions: Vec<DegradedActionSpec>,
    pub details_limited_over_ipc: bool,
    pub os_settings_supported: bool,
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
    pub os_settings_supported: bool,
}

/// Redacts registered secrets and structured auth/password/token values from diagnostic text,
/// delegating directly to [`voxid::diagnostics::redact_log_message`] (ADR 0182, ADR 0192, ADR 0197).
#[must_use]
pub fn redact_diagnostic_text(text: &str, secrets: &[String]) -> String {
    voxid::diagnostics::redact_log_message(text, secrets)
}

/// Converts a structured [`FaultedDeviceEntry`] into plain-language copy and a redacted technical
/// detail string suitable for `Details / Advanced` (ADR 0197).
#[must_use]
pub fn describe_faulted_device(
    entry: &FaultedDeviceEntry,
    secrets: &[String],
) -> HumanFaultDescription {
    let name = redact_diagnostic_text(&entry.display_name, secrets);
    let safe_name = if name.trim().is_empty() {
        "Audio Device".to_string()
    } else {
        name
    };
    let title = match (entry.source_kind, entry.direction) {
        (FaultedSourceKind::SeButton, _) => format!("SE Button: {safe_name}"),
        (FaultedSourceKind::BgmTrack | FaultedSourceKind::FoleyTrack, _) => {
            format!("{safe_name} (Audio File)")
        }
        (FaultedSourceKind::MasterOutput, _) => format!("{safe_name} (Main Output)"),
        (_, Some(FaultedDeviceDirection::Input)) => {
            if entry.reason_kind == FaultReasonKind::FileMissing {
                format!("{safe_name} (Audio File)")
            } else {
                format!("{safe_name} (Mic)")
            }
        }
        (_, Some(FaultedDeviceDirection::Output)) => format!("{safe_name} (Output)"),
        (_, None) => safe_name.clone(),
    };
    let explanation = match entry.reason_kind {
        FaultReasonKind::DeviceNotFound => format!(
            "\"{safe_name}\" could not be found. It may be unplugged or turned off. Voxid uses it again automatically when it comes back. You can also choose another device, or turn it off if you do not need it right now."
        ),
        FaultReasonKind::PermissionDenied => match entry.source_kind {
            FaultedSourceKind::Input => {
                "Your computer is blocking audio access for this source. Allow permission in System Settings, then press Retry.".to_string()
            }
            _ => "Your computer is blocking audio access. Allow permission in System Settings, then press Retry.".to_string(),
        },
        FaultReasonKind::FileMissing => {
            format!("\"{safe_name}\" audio file could not be found or loaded. Choose a valid audio file to fix it.")
        }
        FaultReasonKind::SampleRateMismatch => format!(
            "\"{safe_name}\" does not match the current audio sample rate. Choose another device or turn it off."
        ),
        FaultReasonKind::StreamOpenFailed => format!(
            "Could not start audio with \"{safe_name}\". Make sure another app is not blocking it, then press Retry or choose another device."
        ),
        FaultReasonKind::Unknown => format!(
            "An unexpected issue occurred with \"{safe_name}\". Press Retry or turn it off if you do not need it."
        ),
    };
    let driver_part = entry
        .driver_device
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("driver_device={}", redact_diagnostic_text(s, secrets)))
        .unwrap_or_else(|| "driver_device=(none)".to_string());
    let technical_detail = format!(
        "id={} kind={:?} reason={:?} {driver_part} raw_error={}",
        redact_diagnostic_text(&entry.device_id, secrets),
        entry.source_kind,
        entry.reason_kind,
        redact_diagnostic_text(&entry.raw_error, secrets),
    );
    HumanFaultDescription {
        title,
        explanation,
        technical_detail,
    }
}

/// What the attached daemon says about the audio that it lost (root ADR 0289). A daemon that is gone,
/// or does not answer, says nothing any more.
fn stopped_audio(input: &DegradedDiagnosisInput<'_>) -> Option<DegradedReasonEntry> {
    let is_answering = input.runtime_mode == Some(RuntimeMode::AttachedClient)
        && matches!(input.daemon_lifecycle, DaemonLifecycleState::Running { .. });
    if !is_answering || input.audio_status.running {
        return None;
    }
    let diagnostics = input.io_diagnostics?;
    let state = diagnostics.io_state;
    let mut explanation = state.stopped_text()?.to_string();
    if diagnostics.recording_closed {
        explanation = format!("{explanation} {RECORDING_CLOSED_TEXT}");
    }
    Some(DegradedReasonEntry {
        reason: DegradedReason::AudioStopped { state },
        title: "Audio stopped".to_string(),
        explanation,
    })
}

/// Classifies the current audio status, warnings, preflight report, and daemon lifecycle into
/// a user-facing diagnosis and prioritized terminal-free recovery actions (ADR 0192, ADR 0197).
#[must_use]
pub fn diagnose_degraded_status(input: &DegradedDiagnosisInput<'_>) -> DegradedDiagnosis {
    let secrets = input.secrets;
    let redact = |s: &str| redact_diagnostic_text(s, secrets);

    let raw_warnings: Vec<&str> = input
        .io_diagnostics
        .map(|d| d.recent_warnings.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let faulted_devices: &[FaultedDeviceEntry] = input
        .io_diagnostics
        .map_or(&[], |d| d.faulted_devices.as_slice());

    let retry_action = if input.runtime_mode == Some(RuntimeMode::AttachedClient) {
        DegradedAction::RestartDaemon
    } else {
        DegradedAction::RetryAudioIo
    };
    let restart_busy = input.io_driver_restarting || input.buffer_switch_in_progress;
    let retry_enabled = if input.runtime_mode == Some(RuntimeMode::AttachedClient) {
        !restart_busy
            && input
                .daemon_lifecycle
                .can_restart(RuntimeMode::AttachedClient)
    } else {
        !restart_busy
    };

    let (mic_perm, sys_perm, preflight_perm_issue) = resolve_permission_issue(input.preflight);
    let fault_has_perm_denied = faulted_devices
        .iter()
        .any(|f| f.reason_kind == FaultReasonKind::PermissionDenied);
    let has_permission_issue = preflight_perm_issue || fault_has_perm_denied;

    // Build per-device / per-file plain-language cards when structured faults exist (ADR 0197).
    let mut has_stream_open_failed = false;
    let device_cards: Vec<FaultedDeviceCard> = faulted_devices
        .iter()
        .map(|entry| {
            if entry.reason_kind == FaultReasonKind::StreamOpenFailed {
                has_stream_open_failed = true;
            }
            let mut desc = describe_faulted_device(entry, secrets);
            let mut card_actions = Vec::new();
            let safe_name = redact(&entry.display_name);
            let label_name = if safe_name.trim().is_empty() {
                "Device".to_string()
            } else {
                safe_name
            };
            match entry.reason_kind {
                FaultReasonKind::FileMissing => {
                    card_actions.push(DegradedActionSpec {
                        action: DegradedAction::ChooseAudioFile {
                            source_id: entry.device_id.clone(),
                            source_kind: entry.source_kind,
                        },
                        label: "Choose Audio File".to_string(),
                        is_primary: true,
                        enabled: true,
                        disabled_reason: None,
                    });
                    let remove_label = match entry.source_kind {
                        FaultedSourceKind::BgmTrack | FaultedSourceKind::FoleyTrack => {
                            Some("Remove from Deck")
                        }
                        FaultedSourceKind::SeButton => Some("Remove Pad"),
                        _ => None,
                    };
                    if let Some(label) = remove_label {
                        card_actions.push(DegradedActionSpec {
                            action: DegradedAction::RemoveAudioFile {
                                source_id: entry.device_id.clone(),
                                source_kind: entry.source_kind,
                            },
                            label: label.to_string(),
                            is_primary: false,
                            enabled: true,
                            disabled_reason: None,
                        });
                    }
                    // Only Inputs can be turned off; SeButton has no `enabled` field (I5).
                    if entry.source_kind == FaultedSourceKind::Input
                        && let Some(dir) = entry.direction
                    {
                        card_actions.push(DegradedActionSpec {
                            action: DegradedAction::TurnOffChannel {
                                device_id: entry.device_id.clone(),
                                direction: dir,
                                display_name: label_name.clone(),
                            },
                            label: format!("Turn Off \"{label_name}\""),
                            is_primary: false,
                            enabled: true,
                            disabled_reason: None,
                        });
                    }
                    card_actions.push(DegradedActionSpec {
                        action: retry_action.clone(),
                        label: "Retry".to_string(),
                        is_primary: false,
                        enabled: retry_enabled,
                        disabled_reason: None,
                    });
                }
                FaultReasonKind::PermissionDenied => {
                    let prefer_system_audio =
                        entry.driver_device.as_deref().is_some_and(|d| {
                            let l = d.to_ascii_lowercase();
                            l.contains("system") || l.contains("application") || l.contains("tap")
                        }) || entry.raw_error.to_ascii_lowercase().contains("screen")
                            || entry
                                .raw_error
                                .to_ascii_lowercase()
                                .contains("system audio");
                    append_permission_actions(
                        &mut card_actions,
                        &mut desc.explanation,
                        mic_perm,
                        sys_perm,
                        true,
                        prefer_system_audio,
                        input.os_settings_supported,
                    );
                    card_actions.push(DegradedActionSpec {
                        action: retry_action.clone(),
                        label: "Retry".to_string(),
                        is_primary: !card_actions.iter().any(|a| a.is_primary && a.enabled),
                        enabled: retry_enabled,
                        disabled_reason: None,
                    });
                }
                FaultReasonKind::DeviceNotFound
                | FaultReasonKind::SampleRateMismatch
                | FaultReasonKind::StreamOpenFailed
                | FaultReasonKind::Unknown => {
                    let can_turn_off = matches!(
                        entry.source_kind,
                        FaultedSourceKind::Input | FaultedSourceKind::OutputBus
                    );
                    if can_turn_off && let Some(dir) = entry.direction {
                        card_actions.push(DegradedActionSpec {
                            action: DegradedAction::TurnOffChannel {
                                device_id: entry.device_id.clone(),
                                direction: dir,
                                display_name: label_name.clone(),
                            },
                            label: format!("Turn Off \"{label_name}\""),
                            is_primary: true,
                            enabled: true,
                            disabled_reason: None,
                        });
                    }
                    if let Some(dir) = entry.direction {
                        card_actions.push(DegradedActionSpec {
                            action: DegradedAction::ChooseAnotherDevice {
                                device_id: entry.device_id.clone(),
                                source_kind: entry.source_kind,
                                direction: dir,
                            },
                            label: "Choose Another Device".to_string(),
                            is_primary: !can_turn_off,
                            enabled: true,
                            disabled_reason: None,
                        });
                    }
                    card_actions.push(DegradedActionSpec {
                        action: retry_action.clone(),
                        label: "Retry".to_string(),
                        is_primary: !can_turn_off && entry.direction.is_none(),
                        enabled: retry_enabled,
                        disabled_reason: None,
                    });
                }
            }
            FaultedDeviceCard {
                entry: entry.clone(),
                friendly_title: desc.title,
                friendly_explanation: desc.explanation,
                technical_detail: desc.technical_detail,
                actions: card_actions,
            }
        })
        .collect();

    let mut reasons = Vec::new();
    let mut has_timer_fallback = false;
    let mut has_buffer_or_rate_mismatch = false;

    // 1. AudioStopped and DaemonDisconnected
    let stopped_audio = stopped_audio(input);
    let has_stopped_audio = stopped_audio.is_some();
    let is_closing_told =
        |reason: &DegradedReasonEntry| reason.explanation.contains(RECORDING_CLOSED_TEXT);
    let has_closed_recording = input
        .last_error
        .is_some_and(|err| err.contains(RECORDING_CLOSED_TEXT))
        && !stopped_audio.as_ref().is_some_and(is_closing_told);
    reasons.extend(stopped_audio);
    if has_closed_recording {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::RecordingClosed,
            title: "Recording stopped".to_string(),
            explanation: RECORDING_CLOSED_TEXT.to_string(),
        });
    }
    let attached_disconnected = !has_stopped_audio
        && input.runtime_mode == Some(RuntimeMode::AttachedClient)
        && (matches!(input.daemon_lifecycle, DaemonLifecycleState::Disconnected)
            || (!input.audio_status.running
                && !matches!(
                    input.daemon_lifecycle,
                    DaemonLifecycleState::Restarting
                        | DaemonLifecycleState::Error { .. }
                        | DaemonLifecycleState::NotResponding { .. }
                        | DaemonLifecycleState::Starting { .. }
                )));
    let not_responding = matches!(
        input.daemon_lifecycle,
        DaemonLifecycleState::NotResponding { .. }
    );
    if not_responding {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::DaemonNotResponding,
            title: "Audio service is not responding".to_string(),
            explanation: "The audio service is running but does not answer, so changes are not possible now. If it does not recover, press Restart Daemon. If the daemon does not stop, you can then force it. Restarting stops the audio and any recording.".to_string(),
        });
    }
    if matches!(
        input.daemon_lifecycle,
        DaemonLifecycleState::Starting { .. }
    ) {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::DaemonStarting,
            title: "Audio service is starting".to_string(),
            explanation: DAEMON_STARTING_EXPLANATION.to_string(),
        });
    }
    if attached_disconnected {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::DaemonDisconnected,
            title: "Audio service disconnected".to_string(),
            explanation: "The connection to the audio service was lost. Press Reconnect Audio Service to start it again.".to_string(),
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
        let explanation = if matches!(
            input.preflight.compatibility,
            Compatibility::ProtocolMismatch { .. }
        ) {
            "The virtual audio driver needs an update to work with this version of Voxid. Press Update Audio Driver below.".to_string()
        } else {
            "The audio service version does not match this version of Voxid. Press Retry or update the audio driver.".to_string()
        };
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::ProtocolMismatch { details },
            title: "Audio component needs an update".to_string(),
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
            title: "Virtual audio driver not installed".to_string(),
            explanation: "Virtual audio devices are unavailable until the driver is installed. Press Install Audio Driver below.".to_string(),
        });
    }

    // 4. PermissionDenied (microphone / system audio)
    if preflight_perm_issue || (fault_has_perm_denied && device_cards.is_empty()) {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::PermissionDenied {
                microphone: mic_perm,
                system_audio: sys_perm,
            },
            title: "Audio permissions required".to_string(),
            explanation: format_permission_explanation(
                mic_perm,
                sys_perm,
                input.os_settings_supported,
            ),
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
            title: "PipeWire audio session unavailable".to_string(),
            explanation: "Cannot connect to PipeWire right now. Virtual devices are paused until the audio session is available again.".to_string(),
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
            title: "Using software timing fallback".to_string(),
            explanation: "Your main speakers or headphones could not be opened, so audio may have extra delay or dropouts. Check that your output device is connected and press Retry.".to_string(),
        });
    }

    // 7. Legacy FaultedCaptureSlots fallback when structured `faulted_devices` is empty (I5).
    let faulted_slots = input.io_diagnostics.map_or(0, |d| d.faulted_slots);
    let capture_open_warnings: Vec<String> = collect_matching_warnings(
        &raw_warnings,
        input.last_error,
        is_capture_open_failed_text,
        &redact,
    );
    if device_cards.is_empty() && (faulted_slots > 0 || !capture_open_warnings.is_empty()) {
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::FaultedCaptureSlots {
                faulted_slots,
                details: capture_open_warnings,
            },
            title: "An audio device could not start".to_string(),
            explanation: "An audio device could not start. Check that your microphone or speakers are connected, then press Retry. Expand Details / Advanced below for technical information.".to_string(),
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
            title: "Audio timing does not match settings".to_string(),
            explanation: if configured_buf < SAFE_BUFFER_FRAMES {
                "Your audio device is using a different buffer size or sample rate. Try Use Safer Buffer (512) or press Retry.".to_string()
            } else {
                "Your audio device is using a different buffer size or sample rate. Press Retry to reconnect.".to_string()
            },
        });
    }

    // 9. UnknownDegraded fallback (only when neither device_cards nor reasons exist)
    let has_daemon_error = matches!(input.daemon_lifecycle, DaemonLifecycleState::Error { .. });
    let has_any_issue_signal = input.is_degraded
        || !input.audio_status.running
        || !faulted_devices.is_empty()
        || !input.preflight.warnings.is_empty()
        || input.last_error.is_some()
        || has_daemon_error;
    if device_cards.is_empty() && reasons.is_empty() && has_any_issue_signal {
        let raw_summary = input
            .last_error
            .or(match input.daemon_lifecycle {
                DaemonLifecycleState::Error { message } => Some(message.as_str()),
                _ => None,
            })
            .or_else(|| raw_warnings.last().copied())
            .unwrap_or("An unexpected audio warning was reported.");
        let redacted_summary_text = redact(raw_summary);
        reasons.push(DegradedReasonEntry {
            reason: DegradedReason::UnknownDegraded {
                summary: redacted_summary_text,
            },
            title: "Unexpected audio issue".to_string(),
            explanation: "Something interrupted audio processing. Press Retry to reconnect, or expand Details / Advanced below for technical information.".to_string(),
        });
    }

    let severity = if !input.audio_status.running
        || matches!(input.daemon_lifecycle, DaemonLifecycleState::Disconnected)
    {
        DiagnosisSeverity::StoppedOrDisconnected
    } else if !device_cards.is_empty() || !reasons.is_empty() || has_any_issue_signal {
        DiagnosisSeverity::Degraded
    } else {
        DiagnosisSeverity::Healthy
    };

    // Never repeat a card or reason title in headline / summary_line (I3).
    let issue_count = device_cards.len() + reasons.len();
    let (headline, summary_line) = match severity {
        DiagnosisSeverity::Healthy => (
            "Audio is working normally".to_string(),
            format!(
                "Running at {} Hz ({} frames configured).",
                input.audio_status.sample_rate_hz, input.configured_buffer_frames
            ),
        ),
        DiagnosisSeverity::Degraded => (
            "Audio needs attention".to_string(),
            if issue_count <= 1 {
                "1 audio source needs your attention.".to_string()
            } else {
                format!("{issue_count} audio sources need your attention.")
            },
        ),
        DiagnosisSeverity::StoppedOrDisconnected => (
            "Audio is stopped".to_string(),
            if issue_count <= 1 {
                "1 item is keeping audio from running.".to_string()
            } else {
                format!("{issue_count} items are keeping audio from running.")
            },
        ),
    };

    let suggest_safe_buffer =
        has_timer_fallback || has_buffer_or_rate_mismatch || has_stream_open_failed;
    let actions = build_main_actions(
        input,
        severity,
        attached_disconnected,
        has_stopped_audio,
        suggest_safe_buffer,
        has_permission_issue,
        mic_perm,
        sys_perm,
        retry_action,
        retry_enabled,
    );
    let advanced_actions = build_advanced_actions(input, restart_busy);

    let redacted_summary = build_redacted_summary(
        input,
        severity,
        &headline,
        &summary_line,
        &device_cards,
        &reasons,
        &raw_warnings,
        &redact,
    );

    DegradedDiagnosis {
        severity,
        headline,
        summary_line,
        device_cards,
        reasons,
        actions,
        advanced_actions,
        details_limited_over_ipc: input.io_diagnostics_unavailable_over_ipc,
        os_settings_supported: input.os_settings_supported,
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
    // `runs shorter cycle than output` / `capture_block_policy` hints belong in
    // `Details / Advanced` and Settings -> Audio rather than main-view device errors (ADR 0203).
    lower.contains("capture buffer size mismatch")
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
    os_settings_supported: bool,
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
    if !os_settings_supported {
        return match (mic_issue, sys_issue) {
            (true, true) => "Open your computer's privacy settings to allow microphone and system audio recording access, then press Retry.".to_string(),
            (true, false) => "Open your computer's privacy settings to allow microphone access, then press Retry.".to_string(),
            (false, true) => "Open your computer's privacy settings to allow system audio recording access, then press Retry.".to_string(),
            (false, false) => "Open your computer's privacy settings to review audio permissions, then press Retry.".to_string(),
        };
    }
    match (mic_issue, sys_issue) {
        (true, true) => "Microphone and system audio recording permissions are needed. Allow access below or open System Settings.".to_string(),
        (true, false) => "Microphone permission is needed. Allow access below or open System Mic Settings.".to_string(),
        (false, true) => "System audio recording permission is needed. Allow access below or open System Sound Settings.".to_string(),
        (false, false) => "Audio permissions need review in System Settings.".to_string(),
    }
}

fn append_permission_actions(
    actions: &mut Vec<DegradedActionSpec>,
    guidance_target: &mut String,
    mic_perm: MicrophonePermission,
    sys_perm: SystemAudioPermission,
    from_fault_entry: bool,
    prefer_system_audio: bool,
    os_settings_supported: bool,
) {
    let mut added_any = false;
    let mic_denied = matches!(
        mic_perm,
        MicrophonePermission::Denied | MicrophonePermission::Restricted
    );
    let sys_denied = matches!(sys_perm, SystemAudioPermission::Denied);

    if mic_perm == MicrophonePermission::NotDetermined && os_settings_supported {
        actions.push(DegradedActionSpec {
            action: DegradedAction::RequestMicrophoneAccess,
            label: "Allow Microphone Access".to_string(),
            is_primary: true,
            enabled: true,
            disabled_reason: None,
        });
        added_any = true;
    } else if mic_denied || (from_fault_entry && !prefer_system_audio && !sys_denied) {
        if os_settings_supported {
            actions.push(DegradedActionSpec {
                action: DegradedAction::OpenMicrophoneSettings,
                label: "Open System Mic Settings".to_string(),
                is_primary: true,
                enabled: true,
                disabled_reason: None,
            });
            added_any = true;
        } else {
            *guidance_target = "Open your computer's privacy settings to allow microphone access, then press Retry.".to_string();
        }
    }

    if sys_perm == SystemAudioPermission::NotDetermined && os_settings_supported {
        actions.push(DegradedActionSpec {
            action: DegradedAction::RequestSystemAudioAccess,
            label: "Allow System Audio Access".to_string(),
            is_primary: !added_any,
            enabled: true,
            disabled_reason: None,
        });
    } else if sys_denied || (from_fault_entry && prefer_system_audio) {
        if os_settings_supported {
            actions.push(DegradedActionSpec {
                action: DegradedAction::OpenSystemAudioSettings,
                label: "Open System Sound Settings".to_string(),
                is_primary: !added_any,
                enabled: true,
                disabled_reason: None,
            });
        } else {
            *guidance_target = "Open your computer's privacy settings to allow system audio recording access, then press Retry.".to_string();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_main_actions(
    input: &DegradedDiagnosisInput<'_>,
    severity: DiagnosisSeverity,
    attached_disconnected: bool,
    has_stopped_audio: bool,
    suggest_safe_buffer: bool,
    has_permission_issue: bool,
    mic_perm: MicrophonePermission,
    sys_perm: SystemAudioPermission,
    retry_action: DegradedAction,
    retry_enabled: bool,
) -> Vec<DegradedActionSpec> {
    let mut actions = Vec::new();
    if severity == DiagnosisSeverity::Healthy {
        return actions;
    }

    // Use Safer Buffer (512) ONLY when configured_buffer_frames < 512 and buffer-related issue exists (I4).
    if suggest_safe_buffer && input.configured_buffer_frames < SAFE_BUFFER_FRAMES {
        let (enabled, disabled_reason) = if input.buffer_switch_in_progress {
            (
                false,
                Some("Changing audio timing is already in progress.".to_string()),
            )
        } else if input.io_driver_restarting {
            (
                false,
                Some("Audio recovery is already in progress.".to_string()),
            )
        } else {
            (true, None)
        };
        actions.push(DegradedActionSpec {
            action: DegradedAction::SwitchToSafeBuffer {
                target_frames: SAFE_BUFFER_FRAMES,
            },
            label: "Use Safer Buffer (512)".to_string(),
            is_primary: true,
            enabled,
            disabled_reason,
        });
    }

    // Driver install / update (only when applicable).
    match input.preflight.compatibility {
        Compatibility::NotInstalled => {
            actions.push(DegradedActionSpec {
                action: DegradedAction::InstallDriver,
                label: "Install Audio Driver".to_string(),
                is_primary: actions.is_empty(),
                enabled: !input.driver_operation_in_progress,
                disabled_reason: input
                    .driver_operation_in_progress
                    .then(|| "A driver update is already in progress.".to_string()),
            });
        }
        Compatibility::ProtocolMismatch { .. } => {
            actions.push(DegradedActionSpec {
                action: DegradedAction::UpdateDriver,
                label: "Update Audio Driver".to_string(),
                is_primary: actions.is_empty(),
                enabled: !input.driver_operation_in_progress,
                disabled_reason: input
                    .driver_operation_in_progress
                    .then(|| "A driver update is already in progress.".to_string()),
            });
        }
        Compatibility::Compatible | Compatibility::NotApplicable => {}
    }

    // Permission actions (4-way branch gated by `os_settings_supported`).
    if has_permission_issue {
        let mut unused_guidance = String::new();
        append_permission_actions(
            &mut actions,
            &mut unused_guidance,
            mic_perm,
            sys_perm,
            false,
            false,
            input.os_settings_supported,
        );
    }

    // Always provide a friendly Retry / Reconnect Audio Service action in the main area when non-healthy (I5).
    let retry_label = if attached_disconnected {
        "Reconnect Audio Service".to_string()
    } else if has_stopped_audio
        || matches!(
            input.daemon_lifecycle,
            DaemonLifecycleState::NotResponding { .. } | DaemonLifecycleState::Starting { .. }
        )
    {
        "Restart Daemon".to_string()
    } else {
        "Retry".to_string()
    };
    let retry_primary = actions.is_empty();
    actions.push(DegradedActionSpec {
        action: retry_action,
        label: retry_label,
        is_primary: retry_primary,
        enabled: retry_enabled,
        disabled_reason: (!retry_enabled)
            .then(|| "Audio recovery is already in progress or unavailable.".to_string()),
    });

    actions
}

fn build_advanced_actions(
    input: &DegradedDiagnosisInput<'_>,
    restart_busy: bool,
) -> Vec<DegradedActionSpec> {
    let mut actions = Vec::new();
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
            label: "Restart Daemon".to_string(),
            is_primary: false,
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
            label: "Retry Audio I/O".to_string(),
            is_primary: false,
            enabled,
            disabled_reason,
        });
    }

    let (driver_enabled, driver_disabled_reason) =
        if input.preflight.compatibility == Compatibility::NotApplicable {
            (
                false,
                Some("No separate system driver is required on this platform.".to_string()),
            )
        } else {
            (true, None)
        };
    actions.push(DegradedActionSpec {
        action: DegradedAction::OpenDriverSettings,
        label: "Open Driver Settings".to_string(),
        is_primary: false,
        enabled: driver_enabled,
        disabled_reason: driver_disabled_reason,
    });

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
        label: "Open Logs".to_string(),
        is_primary: false,
        enabled: logs_enabled,
        disabled_reason: logs_disabled_reason,
    });

    actions.push(DegradedActionSpec {
        action: DegradedAction::CopyDiagnosticSummary,
        label: "Copy Diagnostic Summary".to_string(),
        is_primary: false,
        enabled: true,
        disabled_reason: None,
    });

    actions
}

#[allow(clippy::too_many_arguments)]
fn build_redacted_summary(
    input: &DegradedDiagnosisInput<'_>,
    severity: DiagnosisSeverity,
    headline: &str,
    summary_line: &str,
    device_cards: &[FaultedDeviceCard],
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
            "io_diagnostics: clock_mode={:?} faulted_slots={} faulted_devices={} capture_streams={}",
            diag.clock_mode,
            diag.faulted_slots,
            diag.faulted_devices.len(),
            diag.capture_stream_metrics.len()
        ));
    }
    if !device_cards.is_empty() {
        lines.push("faulted_devices:".to_string());
        for card in device_cards {
            lines.push(format!(
                "- {}: {} ({})",
                card.friendly_title, card.friendly_explanation, card.technical_detail
            ));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr0259_i11_missing_device_card_says_it_comes_back() {
        let entry = FaultedDeviceEntry {
            device_id: "out-1".to_string(),
            display_name: "FOSTEX USB AUDIO HP-A4".to_string(),
            source_kind: FaultedSourceKind::MasterOutput,
            direction: Some(FaultedDeviceDirection::Output),
            driver_device: Some("AppleUSBAudioEngine:FOSTEX".to_string()),
            reason_kind: FaultReasonKind::DeviceNotFound,
            raw_error: "audio device went away while in use".to_string(),
        };
        assert_eq!(
            describe_faulted_device(&entry, &[]).explanation,
            "\"FOSTEX USB AUDIO HP-A4\" could not be found. It may be unplugged or turned off. \
             Voxid uses it again automatically when it comes back. You can also choose another \
             device, or turn it off if you do not need it right now."
        );
    }

    /// The connection is there, so the text says what happened to the audio instead.
    #[test]
    fn adr0289_i9_status_shows_stopped_audio() {
        let preflight = PreflightReport {
            compatibility: Compatibility::Compatible,
            microphone: MicrophonePermission::Authorized,
            system_audio: SystemAudioPermission::Authorized,
            warnings: Vec::new(),
            virtual_routing_ready: true,
        };
        let diagnose = |daemon_lifecycle: &DaemonLifecycleState,
                        io_state,
                        running,
                        recording_closed,
                        last_error| {
            let status = AudioEngineStatus {
                running,
                sample_rate_hz: 48_000,
                block_size_frames: 512,
                estimated_latency_ms: 0.0,
                latency_metrics: voxid::telemetry::DeviceLatencyMetrics::default(),
                clock_mode: IoClockMode::TimerFallback,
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
            };
            let diagnostics = IoDiagnosticsSnapshot {
                io_state,
                recording_closed,
                ..IoDiagnosticsSnapshot::default()
            };
            diagnose_degraded_status(&DegradedDiagnosisInput {
                runtime_mode: Some(RuntimeMode::AttachedClient),
                audio_status: &status,
                planned_clock_mode: IoClockMode::TimerFallback,
                configured_buffer_frames: 512,
                is_degraded: false,
                has_io_driver: false,
                io_diagnostics: Some(&diagnostics),
                io_diagnostics_unavailable_over_ipc: false,
                daemon_lifecycle,
                preflight: &preflight,
                last_error,
                secrets: &[],
                io_driver_restarting: false,
                buffer_switch_in_progress: false,
                driver_operation_in_progress: false,
                os_settings_supported: true,
            })
        };
        let connected = DaemonLifecycleState::Running { pid: Some(42) };
        let texts = [
            (
                IoState::Rebuilding,
                "Audio stopped unexpectedly. Voxid is starting it again.",
            ),
            (
                IoState::Stalled,
                "Audio devices are not responding. If audio does not come back, press Restart Daemon.",
            ),
            (
                IoState::GaveUp,
                "Audio could not be started again. Turn off or change the device that fails, or press Restart Daemon.",
            ),
        ];
        let told = Some(RECORDING_CLOSED_TEXT);
        for (state, text) in texts {
            let diagnosis = diagnose(&connected, state, false, false, None);
            assert_eq!(diagnosis.severity, DiagnosisSeverity::StoppedOrDisconnected);
            assert_eq!(diagnosis.reasons.len(), 1, "{state:?}");
            assert_eq!(diagnosis.reasons[0].explanation, text);
            let mut actions = diagnosis.actions.iter();
            assert!(actions.any(|action| action.label == "Restart Daemon"
                && action.action == DegradedAction::RestartDaemon
                && action.enabled));

            let with_recording = diagnose(&connected, state, false, true, told);
            assert_eq!(with_recording.reasons.len(), 1, "it is said twice");
            assert_eq!(
                with_recording.reasons[0].explanation,
                format!("{text} Recording stopped because audio stopped.")
            );

            // What it said last is no news of a daemon that is gone.
            let gone = diagnose(
                &DaemonLifecycleState::Disconnected,
                state,
                false,
                true,
                None,
            );
            assert_eq!(gone.reasons.len(), 1);
            assert_eq!(gone.reasons[0].reason, DegradedReason::DaemonDisconnected);
        }
        let running = diagnose(&connected, IoState::Running, true, false, None);
        assert_eq!(running.severity, DiagnosisSeverity::Healthy);
        let back = diagnose(&connected, IoState::Running, true, true, told);
        assert_eq!(back.reasons.len(), 1);
        assert_eq!(back.reasons[0].reason, DegradedReason::RecordingClosed);
        assert_eq!(back.reasons[0].explanation, RECORDING_CLOSED_TEXT);
    }
}
