use voxid::engine::RuntimeMode;

/// Origin of a quit request routed through the unified quit guard flow (ADR 0175).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitRequestSource {
    CmdQ,
    MenuQuit,
    WindowClose,
    TrayQuitGui,
    TrayStopEngineAndQuit,
}

/// Engine lifecycle policy applied once a quit request is approved (ADR 0175).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitTargetMode {
    /// Keep the resident daemon running and exit only the GUI process (`AttachedClient`).
    DetachKeepDaemon,
    /// Stop the engine/daemon, restore OS output mute, and exit (explicit stop or no connected daemon).
    StopEngine,
}

/// Execution strategy chosen for an approved quit operation (ADR 0185).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitExecutionAction {
    /// Keep daemon connection and tray icon alive while hiding the window in low-CPU mode.
    EnterTrayResident,
    /// Shut down bridge and exit process (when `system-tray` is unavailable or disabled).
    DetachAndExitProcess,
    /// Restore OS output mute, stop engine/daemon, and exit process completely.
    StopEngineAndExitProcess,
}

/// Resolves the [`QuitExecutionAction`] from `target_mode` and whether the native tray is active (ADR 0185).
#[must_use]
pub const fn resolve_quit_execution_action(
    target_mode: QuitTargetMode,
    tray_active: bool,
) -> QuitExecutionAction {
    match target_mode {
        QuitTargetMode::StopEngine => QuitExecutionAction::StopEngineAndExitProcess,
        QuitTargetMode::DetachKeepDaemon => {
            if tray_active {
                QuitExecutionAction::EnterTrayResident
            } else {
                QuitExecutionAction::DetachAndExitProcess
            }
        }
    }
}

/// Reasons that block an immediate unconfirmed quit (ADR 0175).
///
/// Marked `#[non_exhaustive]` so rc3 network transmission guards (ADRs 0169 / 0172)
/// can be added without altering the quit control flow.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuitGuardReason {
    /// Local WAV recording is active.
    RecordingActive { elapsed_ms: u64 },
    /// Devices that were turned off, muted or removed may still play (root ADR 0278).
    TurningOffDevices,
}

/// Snapshot of runtime state evaluated by [`QuitGuardPredicate`] functions (ADR 0175).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuitGuardContext {
    pub recording_active: bool,
    pub recording_elapsed_ms: u64,
}

/// Extensible predicate returning a blocking reason when quitting requires confirmation (ADR 0175).
pub type QuitGuardPredicate = fn(&QuitGuardContext) -> Option<QuitGuardReason>;

/// Default rc2 quit guard predicate checking whether local WAV recording is active.
#[must_use]
pub fn recording_active_guard(ctx: &QuitGuardContext) -> Option<QuitGuardReason> {
    if ctx.recording_active {
        Some(QuitGuardReason::RecordingActive {
            elapsed_ms: ctx.recording_elapsed_ms,
        })
    } else {
        None
    }
}

/// Default predicates checked by `VoxidApp::request_quit` (ADR 0175).
pub const DEFAULT_QUIT_GUARD_PREDICATES: &[QuitGuardPredicate] = &[recording_active_guard];

/// User action chosen in the quit confirmation modal (ADR 0175).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitConfirmationChoice {
    Cancel,
    QuitKeepDaemonRunning,
    StopActiveAndQuit,
}

/// Pure display plan for the quit confirmation modal (ADR 0175).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuitConfirmationPlan {
    pub target_mode: QuitTargetMode,
    pub reasons: Vec<QuitGuardReason>,
    pub title: String,
    pub message: String,
    pub cancel_label: &'static str,
    pub keep_running_label: Option<&'static str>,
    pub stop_and_quit_label: &'static str,
}

/// Currently displayed quit confirmation state held by `VoxidApp` (ADR 0175).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuitConfirmationState {
    pub source: QuitRequestSource,
    pub plan: QuitConfirmationPlan,
}

/// Result of attempting to quit through `VoxidApp::request_quit` (ADR 0175).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitRequestOutcome {
    Ignored,
    ProceedQuit(QuitTargetMode),
    ShowConfirmation(QuitTargetMode),
}

/// Returns whether `keystroke` matches macOS `Cmd+Q` (exact modifier match, ASCII case-insensitive).
///
/// Always returns `false` on non-macOS platforms (ADR 0175).
#[must_use]
pub fn is_quit_shortcut(keystroke: &gpui::Keystroke) -> bool {
    is_quit_shortcut_with_platform(keystroke, cfg!(target_os = "macos"))
}

/// Platform-parameterized helper for [`is_quit_shortcut`] so macOS and non-macOS behavior
/// can both be unit-tested on any host (ADR 0175).
#[must_use]
pub fn is_quit_shortcut_with_platform(keystroke: &gpui::Keystroke, is_macos: bool) -> bool {
    if !is_macos || !keystroke.key.eq_ignore_ascii_case("q") {
        return false;
    }
    let modifiers = &keystroke.modifiers;
    modifiers.platform && !modifiers.control && !modifiers.alt && !modifiers.shift
}

/// Resolves the [`QuitTargetMode`] for a request source and runtime connection state (ADR 0175).
#[must_use]
pub const fn resolve_quit_target_mode(
    source: QuitRequestSource,
    runtime_mode: RuntimeMode,
    daemon_connected: bool,
) -> Option<QuitTargetMode> {
    let can_detach = matches!(runtime_mode, RuntimeMode::AttachedClient) && daemon_connected;
    match source {
        QuitRequestSource::TrayStopEngineAndQuit => Some(QuitTargetMode::StopEngine),
        QuitRequestSource::TrayQuitGui => {
            if can_detach {
                Some(QuitTargetMode::DetachKeepDaemon)
            } else {
                None
            }
        }
        QuitRequestSource::CmdQ | QuitRequestSource::MenuQuit | QuitRequestSource::WindowClose => {
            if can_detach {
                Some(QuitTargetMode::DetachKeepDaemon)
            } else {
                Some(QuitTargetMode::StopEngine)
            }
        }
    }
}

/// Collects all active [`QuitGuardReason`] values returned by `predicates` (ADR 0175).
#[must_use]
pub fn evaluate_quit_guards(
    predicates: &[QuitGuardPredicate],
    ctx: &QuitGuardContext,
) -> Vec<QuitGuardReason> {
    predicates.iter().filter_map(|pred| pred(ctx)).collect()
}

fn format_elapsed_mm_ss(elapsed_ms: u64) -> String {
    let total_secs = elapsed_ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins:02}:{secs:02}")
}

fn describe_guard_reason(reason: &QuitGuardReason) -> String {
    match reason {
        QuitGuardReason::RecordingActive { elapsed_ms } => {
            format!(
                "Recording is active ({})",
                format_elapsed_mm_ss(*elapsed_ms)
            )
        }
        QuitGuardReason::TurningOffDevices => TURNING_OFF_MESSAGE.to_string(),
    }
}

/// Builds a [`QuitConfirmationPlan`] when one or more quit guards are active (ADR 0175).
///
/// Returns `None` when `reasons` is empty.
#[must_use]
pub fn build_quit_confirmation_plan(
    target_mode: QuitTargetMode,
    reasons: Vec<QuitGuardReason>,
) -> Option<QuitConfirmationPlan> {
    if reasons.is_empty() {
        return None;
    }

    let single_recording = matches!(
        reasons.as_slice(),
        [QuitGuardReason::RecordingActive { .. }]
    );

    if single_recording {
        let elapsed_ms = match &reasons[0] {
            QuitGuardReason::RecordingActive { elapsed_ms } => *elapsed_ms,
            #[allow(unreachable_patterns)]
            _ => 0,
        };
        let elapsed = format_elapsed_mm_ss(elapsed_ms);
        let (message, keep_running_label) = match target_mode {
            QuitTargetMode::DetachKeepDaemon => (
                format!(
                    "Recording is currently active ({elapsed}). You can keep the daemon recording in the background, or stop recording and finalize the WAV file before quitting."
                ),
                Some("Quit GUI (Keep Recording)"),
            ),
            QuitTargetMode::StopEngine => (
                format!(
                    "Recording is currently active ({elapsed}). Quitting will stop the audio engine and finalize the WAV file."
                ),
                None,
            ),
        };
        return Some(QuitConfirmationPlan {
            target_mode,
            reasons,
            title: "Recording in Progress".to_string(),
            message,
            cancel_label: "Cancel",
            keep_running_label,
            stop_and_quit_label: "Stop Recording & Quit",
        });
    }

    let lines = reasons
        .iter()
        .map(describe_guard_reason)
        .collect::<Vec<_>>()
        .join("\n");
    let (title, keep_running_label, message) = match target_mode {
        QuitTargetMode::DetachKeepDaemon => (
            "Active Tasks in Progress".to_string(),
            Some("Quit GUI (Keep Running)"),
            format!(
                "{lines}\nYou can keep the daemon running in the background, or stop active tasks before quitting."
            ),
        ),
        QuitTargetMode::StopEngine => (
            "Active Tasks in Progress".to_string(),
            None,
            format!("{lines}\nQuitting will stop active tasks and the audio engine."),
        ),
    };

    Some(QuitConfirmationPlan {
        target_mode,
        reasons,
        title,
        message,
        cancel_label: "Cancel",
        keep_running_label,
        stop_and_quit_label: "Stop All & Quit",
    })
}

const TURNING_OFF_MESSAGE: &str = "Turning off inputs and outputs before quitting...";

/// Display plan while a quit waits for devices to be silent. The quit goes on by itself then
/// (root ADR 0278).
#[must_use]
pub fn turning_off_quit_plan(target_mode: QuitTargetMode) -> QuitConfirmationPlan {
    QuitConfirmationPlan {
        target_mode,
        reasons: vec![QuitGuardReason::TurningOffDevices],
        title: "Quitting".to_string(),
        message: TURNING_OFF_MESSAGE.to_string(),
        cancel_label: "Cancel",
        keep_running_label: None,
        stop_and_quit_label: "Quit Anyway",
    }
}

/// Pure display plan for the restart-GUI-while-recording confirmation (root ADR 0227).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiRestartConfirmationPlan {
    pub reasons: Vec<QuitGuardReason>,
    pub title: String,
    pub message: String,
    pub cancel_label: &'static str,
    pub proceed_label: &'static str,
}

/// Builds a [`GuiRestartConfirmationPlan`] when one or more guards are active (root ADR 0227).
///
/// Returns `None` when `reasons` is empty.
#[must_use]
pub fn build_gui_restart_confirmation_plan(
    reasons: Vec<QuitGuardReason>,
) -> Option<GuiRestartConfirmationPlan> {
    if reasons.is_empty() {
        return None;
    }
    let (title, message) = match reasons.as_slice() {
        [QuitGuardReason::RecordingActive { elapsed_ms }] => (
            "Restart GUI While Recording?".to_string(),
            format!(
                "Recording is currently active ({}). The daemon keeps recording while the GUI restarts.",
                format_elapsed_mm_ss(*elapsed_ms)
            ),
        ),
        _ => (
            "Restart GUI?".to_string(),
            "An active background task is still running. The daemon keeps running while the GUI restarts."
                .to_string(),
        ),
    };
    Some(GuiRestartConfirmationPlan {
        reasons,
        title,
        message,
        cancel_label: "Cancel",
        proceed_label: "Restart GUI",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_adr0227_i15_empty_reasons_yield_no_plan() {
        assert_eq!(build_gui_restart_confirmation_plan(Vec::new()), None);
    }

    #[test]
    fn root_adr0227_i15_recording_plan_has_title_elapsed_and_two_buttons() {
        let plan = build_gui_restart_confirmation_plan(vec![QuitGuardReason::RecordingActive {
            elapsed_ms: 83_400,
        }])
        .expect("plan");
        assert_eq!(plan.title, "Restart GUI While Recording?");
        assert_eq!(
            plan.message,
            "Recording is currently active (01:23). The daemon keeps recording while the GUI restarts."
        );
        assert_eq!(plan.cancel_label, "Cancel");
        assert_eq!(plan.proceed_label, "Restart GUI");
        assert_eq!(
            plan.reasons,
            vec![QuitGuardReason::RecordingActive { elapsed_ms: 83_400 }]
        );
    }

    #[test]
    fn root_adr0227_i15_zero_elapsed_formats_as_00_00() {
        let plan = build_gui_restart_confirmation_plan(vec![QuitGuardReason::RecordingActive {
            elapsed_ms: 0,
        }])
        .expect("plan");
        assert!(plan.message.contains("(00:00)"), "{}", plan.message);
    }

    #[test]
    fn root_adr0227_i15_multiple_reasons_use_generic_text() {
        let reasons = vec![
            QuitGuardReason::RecordingActive { elapsed_ms: 1_000 },
            QuitGuardReason::RecordingActive { elapsed_ms: 2_000 },
        ];
        let plan = build_gui_restart_confirmation_plan(reasons.clone()).expect("plan");
        assert_eq!(plan.title, "Restart GUI?");
        assert_eq!(
            plan.message,
            "An active background task is still running. The daemon keeps running while the GUI restarts."
        );
        assert_eq!(plan.cancel_label, "Cancel");
        assert_eq!(plan.proceed_label, "Restart GUI");
        assert_eq!(plan.reasons, reasons);
    }
}
