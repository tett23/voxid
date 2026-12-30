//! Unified quit execution controller delegating pure decisions to `crate::quit_guard`
//! (root ADR 0178 Phase 4, ADR 0175, ADR 0185).

use gpui::App;

use super::{VoxidApp, apply_tray_resident_hide, apply_tray_resident_show};
use crate::quit_guard::{
    QuitExecutionAction, QuitRequestOutcome, QuitRequestSource, QuitTargetMode,
    resolve_quit_execution_action,
};
use crate::tray::TrayDispatchOutcome;

/// Executes the GPUI window/process effect for a resolved [`QuitExecutionAction`] (ADR 0185).
///
/// Returns `true` when the caller should permit the window or process to close immediately.
pub fn execute_quit_action(action: QuitExecutionAction, cx: &mut App) -> bool {
    match action {
        QuitExecutionAction::EnterTrayResident => {
            apply_tray_resident_hide(cx);
            false
        }
        QuitExecutionAction::DetachAndExitProcess
        | QuitExecutionAction::StopEngineAndExitProcess => {
            cx.quit();
            true
        }
    }
}

/// Resolves and executes the GPUI window/process effect for `mode` and `tray_active` (ADR 0185).
pub fn execute_quit_target_mode(mode: QuitTargetMode, tray_active: bool, cx: &mut App) -> bool {
    execute_quit_action(resolve_quit_execution_action(mode, tray_active), cx)
}

/// Applies the GPUI side effect for a [`QuitRequestOutcome`] returned by `VoxidApp::request_quit`.
///
/// Returns `true` when the caller should allow the window to close (used by `on_window_should_close`).
pub fn handle_quit_request_outcome(
    outcome: QuitRequestOutcome,
    tray_active: bool,
    cx: &mut App,
) -> bool {
    match outcome {
        QuitRequestOutcome::ProceedQuit(mode) => execute_quit_target_mode(mode, tray_active, cx),
        QuitRequestOutcome::ShowConfirmation(_) => {
            apply_tray_resident_show(cx);
            false
        }
        QuitRequestOutcome::Ignored => false,
    }
}

/// Maps a [`QuitTargetMode`] and `tray_active` flag to a [`TrayDispatchOutcome`] (ADR 0164 / 0185).
#[must_use]
pub const fn tray_outcome_for_quit_mode(
    mode: QuitTargetMode,
    tray_active: bool,
) -> TrayDispatchOutcome {
    match resolve_quit_execution_action(mode, tray_active) {
        QuitExecutionAction::EnterTrayResident => TrayDispatchOutcome::EnterTrayResident,
        QuitExecutionAction::DetachAndExitProcess => TrayDispatchOutcome::QuitGuiKeepDaemon,
        QuitExecutionAction::StopEngineAndExitProcess => TrayDispatchOutcome::StopEngineAndQuit,
    }
}

/// Whether an approved quit ends this process and leaves the daemon playing.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn leaves_daemon_running(mode: QuitTargetMode, tray_active: bool) -> bool {
    resolve_quit_execution_action(mode, tray_active) == QuitExecutionAction::DetachAndExitProcess
}

/// Applies approved quit state transitions and bridge teardown on `VoxidApp` (ADR 0175 / 0185).
///
/// Returns `true` when the process is committed to exit (`false` when entering tray-resident mode).
///
/// Only `Stop Engine & Quit` also stops the OS service of the daemon (root ADR 0242). Other
/// sources stop the engine merely because no daemon is connected.
pub fn apply_quit_execution(
    app: &mut VoxidApp,
    source: QuitRequestSource,
    mode: QuitTargetMode,
) -> bool {
    match resolve_quit_execution_action(mode, app.resident.is_tray_active()) {
        QuitExecutionAction::EnterTrayResident => {
            app.resident.enter_tray_resident();
            app.close_overlay_of(crate::app::OverlayKind::QuitConfirmation);
            false
        }
        QuitExecutionAction::StopEngineAndExitProcess => {
            app.resident.begin_exit(true);
            app.restore_os_output_mute_on_exit();
            #[cfg(not(target_family = "wasm"))]
            let service_stopped = matches!(source, QuitRequestSource::TrayStopEngineAndQuit)
                && app.bridge_link.stop_service();
            #[cfg(target_family = "wasm")]
            let service_stopped = {
                let _ = source;
                false
            };
            if let Some(bridge) = &mut app.bridge {
                let result = if service_stopped {
                    bridge.shutdown()
                } else {
                    bridge.stop_engine_and_shutdown()
                };
                if let Err(err) = result {
                    app.last_error = Some(err.to_string());
                }
            }
            app.close_overlay_of(crate::app::OverlayKind::QuitConfirmation);
            app.resident.commit_quit();
            true
        }
        QuitExecutionAction::DetachAndExitProcess => {
            app.resident.begin_exit(false);
            if let Some(bridge) = &mut app.bridge {
                #[cfg(not(target_family = "wasm"))]
                let result = bridge.shutdown_silencing();
                #[cfg(target_family = "wasm")]
                let result = bridge.shutdown();
                if let Err(err) = result {
                    app.last_error = Some(err.to_string());
                }
            }
            app.close_overlay_of(crate::app::OverlayKind::QuitConfirmation);
            app.resident.commit_quit();
            true
        }
    }
}

/// Shared exit cleanup invoked by both `cx.on_app_quit` and `impl Drop for VoxidApp` (ADR 0175 / I7).
///
/// Preserves OS output mute when exiting an `AttachedClient` without explicit `StopEngine`.
pub fn finalize_app_exit(app: &mut VoxidApp) {
    if app.should_restore_os_mute_on_exit() {
        app.restore_os_output_mute_on_exit();
    }
    if let Some(bridge) = &mut app.bridge {
        #[cfg(not(target_family = "wasm"))]
        let result = bridge.shutdown_at_exit();
        #[cfg(target_family = "wasm")]
        let result = bridge.shutdown();
        if let Err(err) = result {
            app.last_error = Some(err.to_string());
        }
    }
}
