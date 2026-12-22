//! State of the audio driver: its status and preflight, and the progress of an installation or
//! uninstallation (root ADR 0240).

use std::path::PathBuf;
#[cfg(not(target_family = "wasm"))]
use std::sync::mpsc::{Receiver, TryRecvError};

use voxid::driver::{
    Compatibility, DriverInstallState, DriverStatus, GuiDriverInstallOutcome,
    GuiDriverUninstallOutcome, MicrophonePermission, Platform, PreflightReport,
    SystemAudioPermission,
};
use voxid::ui_state::OperationId;

/// Finished driver operation: the loading operation to finish and what the worker reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverOperationCompletion<T> {
    pub op_id: Option<OperationId>,
    /// `None` when the worker ended without an outcome; the status message is already set.
    pub outcome: Option<T>,
}

/// Status of the driver shown in the settings, the sidebar, and the diagnosis.
pub struct DriverSetup {
    platform: Platform,
    driver_status: DriverStatus,
    preflight_report: PreflightReport,
    preflight_status_message: Option<String>,
    driver_install_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    driver_install_rx: Option<Receiver<GuiDriverInstallOutcome>>,
    driver_uninstall_op_id: Option<OperationId>,
    #[cfg(not(target_family = "wasm"))]
    driver_uninstall_rx: Option<Receiver<GuiDriverUninstallOutcome>>,
    os_settings_supported_override: Option<bool>,
}

impl DriverSetup {
    #[must_use]
    pub fn new(status: DriverStatus, report: PreflightReport) -> Self {
        Self {
            platform: status.platform,
            driver_status: status,
            preflight_report: report,
            preflight_status_message: None,
            driver_install_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            driver_install_rx: None,
            driver_uninstall_op_id: None,
            #[cfg(not(target_family = "wasm"))]
            driver_uninstall_rx: None,
            os_settings_supported_override: None,
        }
    }

    /// State while no engine has reported a driver status: nothing applies and nothing warns.
    #[must_use]
    pub fn without_engine() -> Self {
        Self::new(
            DriverStatus {
                platform: Platform::current(),
                install: DriverInstallState::NotApplicable,
                engine_version: voxid::VERSION.to_string(),
                engine_protocol_version: voxid::driver::SHM_PROTOCOL_VERSION,
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                pipewire: None,
            },
            PreflightReport {
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                warnings: Vec::new(),
                virtual_routing_ready: true,
            },
        )
    }

    #[must_use]
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    #[must_use]
    pub const fn status(&self) -> &DriverStatus {
        &self.driver_status
    }

    #[must_use]
    pub const fn preflight(&self) -> &PreflightReport {
        &self.preflight_report
    }

    /// Result of the last driver or permission operation, when there is something to tell.
    #[must_use]
    pub fn status_message(&self) -> Option<&str> {
        self.preflight_status_message.as_deref()
    }

    /// Test override of whether the OS settings panes can be opened (ADR 0197).
    #[must_use]
    pub const fn os_settings_supported_override(&self) -> Option<bool> {
        self.os_settings_supported_override
    }

    /// ドライバ導入または更新の非同期処理が進行中であるとき `true` を返す。
    #[must_use]
    pub const fn is_installing(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.driver_install_op_id.is_some() || self.driver_install_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.driver_install_op_id.is_some()
        }
    }

    /// ドライバアンインストールの非同期処理が進行中であるとき `true` を返す (ADR 0189)。
    #[must_use]
    pub const fn is_uninstalling(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.driver_uninstall_op_id.is_some() || self.driver_uninstall_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.driver_uninstall_op_id.is_some()
        }
    }

    /// Replaces the driver status and the preflight with what the engine reports now.
    pub fn refresh(&mut self, status: DriverStatus, report: PreflightReport) {
        self.platform = status.platform;
        self.driver_status = status;
        self.preflight_report = report;
    }

    /// Shows `message` as the result of the last operation.
    pub fn report(&mut self, message: impl Into<String>) {
        self.preflight_status_message = Some(message.into());
    }

    pub fn clear_status_message(&mut self) {
        self.preflight_status_message = None;
    }

    /// Tracks an installation that `rx` reports; [`Self::poll_install`] returns its outcome.
    #[cfg(not(target_family = "wasm"))]
    pub fn begin_install(&mut self, op_id: OperationId, rx: Receiver<GuiDriverInstallOutcome>) {
        self.driver_install_op_id = Some(op_id);
        self.driver_install_rx = Some(rx);
    }

    /// Tracks an uninstallation that `rx` reports; [`Self::poll_uninstall`] returns its outcome.
    #[cfg(not(target_family = "wasm"))]
    pub fn begin_uninstall(&mut self, op_id: OperationId, rx: Receiver<GuiDriverUninstallOutcome>) {
        self.driver_uninstall_op_id = Some(op_id);
        self.driver_uninstall_rx = Some(rx);
    }

    /// Returns the finished installation once.
    #[cfg(not(target_family = "wasm"))]
    pub fn poll_install(&mut self) -> Option<DriverOperationCompletion<GuiDriverInstallOutcome>> {
        let outcome = match self.driver_install_rx.as_ref()?.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                self.report("Driver install failed: background worker disconnected.");
                None
            }
        };
        self.driver_install_rx = None;
        Some(DriverOperationCompletion {
            op_id: self.driver_install_op_id.take(),
            outcome,
        })
    }

    /// Returns the finished uninstallation once.
    #[cfg(not(target_family = "wasm"))]
    pub fn poll_uninstall(
        &mut self,
    ) -> Option<DriverOperationCompletion<GuiDriverUninstallOutcome>> {
        let outcome = match self.driver_uninstall_rx.as_ref()?.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                self.report("Driver uninstall failed: background worker disconnected.");
                None
            }
        };
        self.driver_uninstall_rx = None;
        Some(DriverOperationCompletion {
            op_id: self.driver_uninstall_op_id.take(),
            outcome,
        })
    }

    /// Sets the status message for `outcome`. Returns `true` when the driver was installed, so the
    /// audio I/O must restart.
    pub fn record_install_outcome(&mut self, outcome: GuiDriverInstallOutcome) -> bool {
        match outcome {
            GuiDriverInstallOutcome::Installed(_) => {
                self.clear_status_message();
                return true;
            }
            GuiDriverInstallOutcome::Cancelled => self.report("Driver installation cancelled."),
            GuiDriverInstallOutcome::BundleMissing { searched_paths } => {
                self.report(bundle_missing_message(&searched_paths));
            }
            GuiDriverInstallOutcome::Failed(err) => {
                self.report(format!("Driver install failed: {err}"));
            }
        }
        false
    }

    /// Sets the status message for `outcome`. Returns `true` when the driver was removed, so the
    /// audio I/O must restart (ADR 0189).
    pub fn record_uninstall_outcome(&mut self, outcome: GuiDriverUninstallOutcome) -> bool {
        match outcome {
            GuiDriverUninstallOutcome::Uninstalled => {
                self.report("Voxid.driver uninstalled.");
                return true;
            }
            GuiDriverUninstallOutcome::NotInstalled => {
                self.report("Voxid.driver is not installed.");
            }
            GuiDriverUninstallOutcome::BundleMissing { searched_paths } => {
                self.report(bundle_missing_message(&searched_paths));
            }
            GuiDriverUninstallOutcome::Cancelled => {
                self.report("Driver uninstallation cancelled.");
            }
            GuiDriverUninstallOutcome::Failed(err) => {
                self.report(format!("Driver uninstall failed: {err}"));
            }
        }
        false
    }

    pub fn override_os_settings_supported_for_test(&mut self, supported: Option<bool>) {
        self.os_settings_supported_override = supported;
    }

    /// Shows the texts of `platform` without changing the driver status.
    pub fn set_platform_for_test(&mut self, platform: Platform) {
        self.platform = platform;
    }

    /// Changes parts of the driver status without an engine that reports them.
    pub fn edit_status_for_test(&mut self, edit: impl FnOnce(&mut DriverStatus)) {
        edit(&mut self.driver_status);
    }

    /// Replaces the preflight without changing the driver status.
    pub fn set_preflight_for_test(&mut self, report: PreflightReport) {
        self.preflight_report = report;
    }
}

fn bundle_missing_message(searched_paths: &[PathBuf]) -> String {
    let first = searched_paths
        .first()
        .map_or_else(|| "Voxid.driver".to_string(), |p| p.display().to_string());
    format!(
        "Voxid.driver bundle not found (checked {first} and {} other locations).",
        searched_paths.len().saturating_sub(1)
    )
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn adr0240_a4_install_completion_is_returned_once() {
        let mut driver = DriverSetup::without_engine();
        assert!(driver.poll_install().is_none());

        let (tx, rx) = channel();
        driver.begin_install(3, rx);
        assert!(driver.is_installing() && !driver.is_uninstalling());
        assert!(driver.poll_install().is_none(), "still running");

        tx.send(GuiDriverInstallOutcome::Cancelled).unwrap();
        assert_eq!(
            driver.poll_install(),
            Some(DriverOperationCompletion {
                op_id: Some(3),
                outcome: Some(GuiDriverInstallOutcome::Cancelled),
            })
        );
        assert!(!driver.is_installing() && driver.poll_install().is_none());
        assert_eq!(driver.status_message(), None);
    }

    #[test]
    fn adr0240_a4_lost_uninstall_worker_finishes_the_operation() {
        let mut driver = DriverSetup::without_engine();
        let (tx, rx) = channel();
        driver.begin_uninstall(4, rx);
        drop(tx);
        assert_eq!(
            driver.poll_uninstall(),
            Some(DriverOperationCompletion {
                op_id: Some(4),
                outcome: None,
            })
        );
        assert!(!driver.is_uninstalling());
        assert_eq!(
            driver.status_message(),
            Some("Driver uninstall failed: background worker disconnected.")
        );
    }

    #[test]
    fn adr0240_a4_only_a_changed_driver_restarts_the_io() {
        let mut driver = DriverSetup::without_engine();
        assert!(
            !driver.record_install_outcome(GuiDriverInstallOutcome::BundleMissing {
                searched_paths: Vec::new(),
            })
        );
        assert_eq!(
            driver.status_message(),
            Some("Voxid.driver bundle not found (checked Voxid.driver and 0 other locations).")
        );
        assert!(
            driver.record_install_outcome(GuiDriverInstallOutcome::Installed(PathBuf::from("/d")))
        );
        assert_eq!(driver.status_message(), None);

        assert!(!driver.record_uninstall_outcome(GuiDriverUninstallOutcome::Cancelled));
        assert!(driver.record_uninstall_outcome(GuiDriverUninstallOutcome::Uninstalled));
        assert_eq!(driver.status_message(), Some("Voxid.driver uninstalled."));
    }

    #[test]
    fn adr0240_a4_refresh_follows_the_reported_platform_and_keeps_the_message() {
        let mut driver = DriverSetup::without_engine();
        driver.report("cancelled");
        let mut status = driver.status().clone();
        status.platform = Platform::Linux;
        let report = driver.preflight().clone();
        driver.refresh(status, report);
        assert_eq!(driver.platform(), Platform::Linux);
        assert_eq!(driver.status_message(), Some("cancelled"));
    }
}
