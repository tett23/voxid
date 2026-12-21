//! `driver_assets` submodule of `VoxidApp` (root ADR 0178).

use super::*;

/// Picker label for a virtual input device, clarifying its OS-side playback direction (root ADR 0221).
pub const VIRTUAL_INPUT_PICKER_LABEL: &str = "Virtual Input (OS Output)";
/// Picker label for a virtual output device, clarifying its OS-side recording direction (root ADR 0221).
pub const VIRTUAL_OUTPUT_PICKER_LABEL: &str = "Virtual Output (OS Input)";
/// Picker label for adding a separated virtual input + virtual output pair in one action (root ADR 0221).
pub const VIRTUAL_IO_PAIR_PICKER_LABEL: &str = "Virtual Input + Virtual Output Pair";

/// Returns whether `query` matches the virtual I/O pair picker label or its aliases (root ADR 0221).
#[must_use]
pub fn matches_virtual_io_pair_query(query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    VIRTUAL_IO_PAIR_PICKER_LABEL
        .to_ascii_lowercase()
        .contains(&q)
        || "virtual pair".contains(&q)
        || "add virtual i/o pair".contains(&q)
}

/// バックグラウンドスレッドで実行した声質キャリブレーションの結果。
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceCalibrationOutcome {
    pub node_id: String,
    pub result: Result<voxid::config::SpeakerBaseline, String>,
}

/// ハードウェアミュート非対応時に `OS Mute` から有効化した `Mute OS Direct` の復元ガード。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OsMuteTapFallbackGuard {
    pub active: bool,
    pub previous_states: Vec<(ChannelId, bool)>,
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn format_import_skip_summary(report: &voxid::fs::AssetImportReport) -> Option<String> {
    if report.skipped.is_empty() {
        return None;
    }
    let details: Vec<String> = report
        .skipped
        .iter()
        .take(3)
        .map(|item| {
            let name = item
                .source_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| item.source_path.display().to_string());
            let reason = match &item.reason {
                voxid::fs::AssetImportSkipReason::NotFound => "not found",
                voxid::fs::AssetImportSkipReason::IsDirectory => "directory",
                voxid::fs::AssetImportSkipReason::UnsupportedExtension => {
                    "unsupported audio format"
                }
                voxid::fs::AssetImportSkipReason::InvalidFileName => "invalid filename",
                voxid::fs::AssetImportSkipReason::CopyFailed(msg) => msg.as_str(),
            };
            format!("{name} ({reason})")
        })
        .collect();
    let extra = report.skipped.len().saturating_sub(3);
    if extra > 0 {
        Some(format!(
            "Skipped {} item(s): {}, +{extra} more",
            report.skipped.len(),
            details.join(", ")
        ))
    } else {
        Some(format!(
            "Skipped {} item(s): {}",
            report.skipped.len(),
            details.join(", ")
        ))
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) const TRUSTED_ZENITY_PATHS: &[&str] =
    &["/usr/bin/zenity", "/bin/zenity", "/usr/local/bin/zenity"];

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn resolve_trusted_binary_path<'a>(candidates: &[&'a str]) -> Option<&'a str> {
    candidates
        .iter()
        .copied()
        .find(|candidate| std::path::Path::new(candidate).is_file())
}

/// Abstracts picking an audio file via the OS file dialog (production vs. test mock) (ADR 0197).
pub trait AudioFilePicker {
    fn is_supported(&self) -> bool;
    fn pick_audio_file(&mut self, prompt: &str) -> Option<String>;
}

/// Production OS audio file dialog backed by `osascript` (macOS) or `zenity` (Linux) (ADR 0197).
#[derive(Debug, Default)]
pub struct SystemAudioFilePicker;

impl AudioFilePicker for SystemAudioFilePicker {
    fn is_supported(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            true
        }
        #[cfg(target_os = "linux")]
        {
            resolve_trusted_binary_path(TRUSTED_ZENITY_PATHS).is_some()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            false
        }
    }

    fn pick_audio_file(&mut self, prompt: &str) -> Option<String> {
        #[cfg(not(target_family = "wasm"))]
        {
            pick_audio_file_via_system_dialog(prompt)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = prompt;
            None
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn pick_audio_file_via_system_dialog(prompt: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose file with prompt \"{}\")",
            voxid::driver::inspect::applescript_escape(prompt)
        );
        let output = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if output.status.success() {
            let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return (!trimmed.is_empty()).then_some(trimmed);
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let _ = prompt;
        let zenity_bin = resolve_trusted_binary_path(TRUSTED_ZENITY_PATHS)?;
        let output = std::process::Command::new(zenity_bin)
            .args(["--file-selection"])
            .output()
            .ok()?;
        if output.status.success() {
            let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return (!trimmed.is_empty()).then_some(trimmed);
        }
        None
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = prompt;
        None
    }
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn pick_directory_via_system_dialog(macos_prompt: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose folder with prompt \"{}\")",
            voxid::driver::inspect::applescript_escape(macos_prompt)
        );
        let output = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if output.status.success() {
            let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return (!trimmed.is_empty()).then_some(trimmed);
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        let _ = macos_prompt;
        let zenity_bin = resolve_trusted_binary_path(TRUSTED_ZENITY_PATHS)?;
        let output = std::process::Command::new(zenity_bin)
            .args(["--file-selection", "--directory"])
            .output()
            .ok()?;
        if output.status.success() {
            let trimmed = String::from_utf8_lossy(&output.stdout).trim().to_string();
            return (!trimmed.is_empty()).then_some(trimmed);
        }
        None
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = macos_prompt;
        None
    }
}

impl VoxidApp {
    /// Injects a mock [`AudioFilePicker`] for automated tests (ADR 0197).
    pub fn set_audio_file_picker_for_test(&mut self, picker: Box<dyn AudioFilePicker>) {
        self.audio_file_picker = picker;
    }

    /// Overrides `os_settings_supported` for automated tests (ADR 0197).
    pub fn set_os_settings_supported_for_test(&mut self, supported: Option<bool>) {
        self.os_settings_supported_override = supported;
    }

    /// Returns whether OS privacy settings panes can be opened in the current environment (ADR 0197).
    #[must_use]
    pub fn is_os_settings_supported(&self) -> bool {
        if let Some(override_val) = self.os_settings_supported_override {
            return override_val;
        }
        self.bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::os_settings_supported)
    }

    /// Clears the active picker, replacement channel target, and search query (ADR 0197).
    pub(crate) fn close_picker(&mut self) -> bool {
        let had_picker = self.active_picker.take().is_some();
        self.active_picker_replace_channel = None;
        if had_picker {
            self.picker_search_query.clear();
        }
        let _ = self.ui.set_active_picker(None);
        had_picker
    }

    pub fn refresh_preflight(&mut self) {
        if let Some(bridge) = &self.bridge {
            self.driver_status = bridge.driver_status();
            self.platform = self.driver_status.platform;
            self.preflight_report = bridge.refresh_preflight();
        }
    }

    /// ドライバ導入または更新の非同期処理が進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_driver_install_in_progress(&self) -> bool {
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
    pub fn is_driver_uninstall_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.driver_uninstall_op_id.is_some() || self.driver_uninstall_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.driver_uninstall_op_id.is_some()
        }
    }

    /// ドライバの導入・更新・アンインストールのいずれかが進行中であるとき `true` を返す (ADR 0189)。
    #[must_use]
    pub fn is_driver_operation_in_progress(&self) -> bool {
        self.is_driver_install_in_progress() || self.is_driver_uninstall_in_progress()
    }

    /// 完了した非同期ドライバ導入の結果を回収し、UI 更新が必要なら `true` を返す。
    pub(crate) fn poll_driver_install(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.driver_install_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(outcome) => {
                    self.driver_install_rx = None;
                    if let Some(op_id) = self.driver_install_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.apply_driver_install_outcome(outcome);
                    if matches!(
                        self.degraded_diagnosis_modal.active_action,
                        Some(DegradedAction::InstallDriver | DegradedAction::UpdateDriver)
                    ) {
                        self.degraded_diagnosis_modal.active_action = None;
                        self.degraded_diagnosis_modal.feedback =
                            Some(match &self.preflight_status_message {
                                Some(msg) => DegradedRecoveryFeedback::Failed {
                                    message: msg.clone(),
                                },
                                None => DegradedRecoveryFeedback::Succeeded {
                                    message: "Driver operation completed.".to_string(),
                                },
                            });
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.driver_install_rx = None;
                    if let Some(op_id) = self.driver_install_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.preflight_status_message =
                        Some("Driver install failed: background worker disconnected.".to_string());
                    self.refresh_preflight();
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// 完了した非同期ドライバアンインストールの結果を回収し、UI 更新が必要なら `true` を返す (ADR 0189)。
    pub(crate) fn poll_driver_uninstall(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.driver_uninstall_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(outcome) => {
                    self.driver_uninstall_rx = None;
                    if let Some(op_id) = self.driver_uninstall_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.apply_driver_uninstall_outcome(outcome);
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.driver_uninstall_rx = None;
                    if let Some(op_id) = self.driver_uninstall_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.preflight_status_message = Some(
                        "Driver uninstall failed: background worker disconnected.".to_string(),
                    );
                    self.refresh_preflight();
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// `GuiDriverInstallOutcome` に応じて `preflight_status_message`、`last_error`、
    /// および `preflight_report` を更新する。
    pub(super) fn apply_driver_install_outcome(&mut self, outcome: GuiDriverInstallOutcome) {
        match outcome {
            GuiDriverInstallOutcome::Installed(_) => {
                self.preflight_status_message = None;
                self.last_error = None;
                if let Some(bridge) = &mut self.bridge {
                    bridge.restart_io_driver_async();
                }
            }
            GuiDriverInstallOutcome::Cancelled => {
                self.preflight_status_message = Some("Driver installation cancelled.".to_string());
            }
            GuiDriverInstallOutcome::BundleMissing { searched_paths } => {
                let first = searched_paths
                    .first()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Voxid.driver".to_string());
                self.preflight_status_message = Some(format!(
                    "Voxid.driver bundle not found (checked {first} and {} other locations).",
                    searched_paths.len().saturating_sub(1)
                ));
            }
            GuiDriverInstallOutcome::Failed(err) => {
                self.preflight_status_message = Some(format!("Driver install failed: {err}"));
            }
        }
        self.refresh_preflight();
    }

    /// `GuiDriverUninstallOutcome` に応じて状態メッセージとプリフライトを更新する (ADR 0189)。
    pub(super) fn apply_driver_uninstall_outcome(&mut self, outcome: GuiDriverUninstallOutcome) {
        match outcome {
            GuiDriverUninstallOutcome::Uninstalled => {
                self.preflight_status_message = Some("Voxid.driver uninstalled.".to_string());
                self.last_error = None;
                if let Some(bridge) = &mut self.bridge {
                    bridge.restart_io_driver_async();
                }
            }
            GuiDriverUninstallOutcome::NotInstalled => {
                self.preflight_status_message = Some("Voxid.driver is not installed.".to_string());
            }
            GuiDriverUninstallOutcome::BundleMissing { searched_paths } => {
                let first = searched_paths
                    .first()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Voxid.driver".to_string());
                self.preflight_status_message = Some(format!(
                    "Voxid.driver bundle not found (checked {first} and {} other locations).",
                    searched_paths.len().saturating_sub(1)
                ));
            }
            GuiDriverUninstallOutcome::Cancelled => {
                self.preflight_status_message =
                    Some("Driver uninstallation cancelled.".to_string());
            }
            GuiDriverUninstallOutcome::Failed(err) => {
                self.preflight_status_message = Some(format!("Driver uninstall failed: {err}"));
            }
        }
        self.refresh_preflight();
    }

    /// Opens the in-app confirmation modal before uninstalling the native driver (ADR 0189).
    pub fn request_uninstall_driver_consent(&mut self) {
        if self.is_driver_operation_in_progress() || !self.can_open_non_confirmation_overlay() {
            return;
        }
        let prompt = ConsentPromptState::uninstall_driver_for(self.platform);
        if !self.show_settings_panel {
            self.clear_other_overlays_for(OverlayKind::Consent);
        } else {
            // Preserve Settings -> Driver underneath the uninstall consent prompt (ADR 0189 / 0191).
            self.close_all_context_menus();
            self.close_picker();
        }
        self.state.consent_prompt = Some(prompt.clone());
        self.ui.open_overlay(OverlayState::Consent(prompt));
    }

    /// Opens the integrated application uninstall confirmation modal from Settings -> Advanced (root ADR 0202).
    pub fn request_uninstall_application_consent(&mut self) {
        if self.is_driver_operation_in_progress() || !self.can_open_non_confirmation_overlay() {
            return;
        }
        let recording_active = self.state.audio_status.recording_active;
        let prompt =
            ConsentPromptState::uninstall_application(self.platform, recording_active, false);
        if !self.show_settings_panel {
            self.clear_other_overlays_for(OverlayKind::Consent);
        } else {
            self.close_all_context_menus();
            self.close_picker();
        }
        self.state.consent_prompt = Some(prompt.clone());
        self.ui.open_overlay(OverlayState::Consent(prompt));
    }

    /// Triggers the integrated uninstall flow with user-data retention policy (root ADR 0202).
    pub fn handle_uninstall_application(&mut self, remove_user_data: bool) {
        let msg = if remove_user_data {
            "Uninstall plan prepared (app, driver, daemon, runtime files, and Voxid-managed user data). Downloads and custom recording folders are protected."
        } else {
            "Uninstall plan prepared (app, driver, daemon, and runtime files). Your settings, profiles, and recordings are preserved."
        };
        self.preflight_status_message = Some(msg.to_string());
    }

    /// Opens the first-run onboarding wizard only when virtual I/O is not ready and
    /// no completion/skip marker has been recorded (root ADR 0202).
    pub fn maybe_open_onboarding_wizard(
        &mut self,
        virtual_io_ready: bool,
        marker: Option<&voxid::install::OnboardingCompletionMarker>,
    ) -> bool {
        if !voxid::install::should_open_onboarding_wizard(virtual_io_ready, marker) {
            return false;
        }
        if !self.can_open_non_confirmation_overlay() {
            return false;
        }
        let wizard = OnboardingWizardState::default();
        self.clear_other_overlays_for(OverlayKind::OnboardingWizard);
        self.onboarding_wizard = Some(wizard.clone());
        self.ui.open_overlay(OverlayState::OnboardingWizard(wizard));
        true
    }

    /// Advances the onboarding wizard to the next step (root ADR 0202).
    pub fn advance_onboarding_step(&mut self) {
        let Some(wizard) = &mut self.onboarding_wizard else {
            return;
        };
        match wizard.step {
            OnboardingStep::WelcomeAndDriver => {
                wizard.step = OnboardingStep::ResidentDaemonOption;
            }
            OnboardingStep::ResidentDaemonOption => {
                wizard.step = OnboardingStep::HealthCheckResult;
            }
            OnboardingStep::HealthCheckResult => {
                self.complete_onboarding_wizard();
                return;
            }
        }
        let updated = wizard.clone();
        self.ui.overlay = OverlayState::OnboardingWizard(updated);
    }

    /// Toggles the optional user-level resident daemon choice in the onboarding wizard (root ADR 0202).
    pub fn toggle_onboarding_install_daemon(&mut self) {
        if let Some(wizard) = &mut self.onboarding_wizard {
            wizard.install_daemon = !wizard.install_daemon;
            let updated = wizard.clone();
            self.ui.overlay = OverlayState::OnboardingWizard(updated);
        }
    }

    fn persist_onboarding_marker(&mut self, completed: bool, skipped: bool) {
        #[cfg(not(target_family = "wasm"))]
        if let Some(config_path) = self.bridge.as_ref().map(|b| b.config_path().to_path_buf()) {
            let marker = voxid::install::OnboardingCompletionMarker {
                completed,
                skipped,
                engine_version: voxid::VERSION.to_string(),
            };
            if let Err(err) = voxid::install::save_onboarding_marker(&config_path, &marker) {
                self.preflight_status_message =
                    Some(format!("Failed to save onboarding state: {err}"));
            }
        }
        #[cfg(target_family = "wasm")]
        let _ = (completed, skipped);
    }

    /// Marks onboarding complete and closes the wizard (root ADR 0202).
    pub fn complete_onboarding_wizard(&mut self) {
        self.persist_onboarding_marker(true, false);
        self.onboarding_wizard = None;
        if matches!(self.ui.overlay, OverlayState::OnboardingWizard(_)) {
            self.ui.close_overlay();
        }
    }

    /// Marks onboarding skipped and closes the wizard (root ADR 0202).
    pub fn skip_onboarding_wizard(&mut self) {
        self.persist_onboarding_marker(false, true);
        self.onboarding_wizard = None;
        if matches!(self.ui.overlay, OverlayState::OnboardingWizard(_)) {
            self.ui.close_overlay();
        }
    }

    pub fn handle_install_or_update_driver(&mut self) {
        if self.is_driver_operation_in_progress() || self.bridge.is_none() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Installing driver", now_ms, false);

        #[cfg(not(target_family = "wasm"))]
        {
            let spawned = self
                .bridge
                .as_mut()
                .and_then(GuiEngineBridge::spawn_install_or_update_driver);
            if let Some(rx) = spawned {
                self.driver_install_op_id = Some(op_id);
                self.driver_install_rx = Some(rx);
                return;
            }
        }

        if let Some(bridge) = &mut self.bridge {
            let outcome = bridge.install_or_update_driver();
            self.state.loading_tracker.finish(op_id);
            self.apply_driver_install_outcome(outcome);
        } else {
            self.state.loading_tracker.finish(op_id);
        }
    }

    /// Executes driver uninstallation asynchronously when supported (ADR 0189).
    pub fn handle_uninstall_driver(&mut self) {
        if self.is_driver_operation_in_progress() || self.bridge.is_none() {
            return;
        }
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Uninstalling driver", now_ms, false);

        #[cfg(not(target_family = "wasm"))]
        {
            let spawned = self
                .bridge
                .as_mut()
                .and_then(GuiEngineBridge::spawn_uninstall_driver);
            if let Some(rx) = spawned {
                self.driver_uninstall_op_id = Some(op_id);
                self.driver_uninstall_rx = Some(rx);
                return;
            }
        }

        if let Some(bridge) = &mut self.bridge {
            let outcome = bridge.uninstall_driver();
            self.state.loading_tracker.finish(op_id);
            self.apply_driver_uninstall_outcome(outcome);
        } else {
            self.state.loading_tracker.finish(op_id);
        }
    }

    /// 声質キャリブレーションが進行中であるとき `true` を返す。
    #[must_use]
    pub fn is_voice_calibration_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.voice_calibration_op_id.is_some() || self.voice_calibration_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            self.voice_calibration_op_id.is_some()
        }
    }

    /// `node_id` を対象に声質キャリブレーションを開始する（非同期、またはフォールバック時は同期）。
    pub fn start_voice_calibration(&mut self, node_id: String) {
        if self.is_voice_calibration_in_progress() || self.bridge.is_none() {
            return;
        }
        let sr = self
            .bridge
            .as_ref()
            .map_or(48_000, |b| b.config().audio.sample_rate.max(8_000));
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Calibrating voice baseline", now_ms, false);
        self.voice_calibration_op_id = Some(op_id);
        self.voice_calibration_node_id = Some(node_id.clone());

        #[cfg(not(target_family = "wasm"))]
        if !self.sync_voice_calibration {
            let (tx, rx) = std::sync::mpsc::channel::<VoiceCalibrationOutcome>();
            self.voice_calibration_rx = Some(rx);
            std::thread::spawn(move || {
                let sample = Self::synthesize_calibration_sample(sr);
                let result = voxid::engine::calibrate_speaker_baseline(&sample, sr)
                    .ok_or_else(|| "failed to extract voiced F0 baseline".to_string());
                let _ = tx.send(VoiceCalibrationOutcome { node_id, result });
            });
            return;
        }

        let sample = Self::synthesize_calibration_sample(sr);
        if let Some(bridge) = &mut self.bridge {
            match bridge.calibrate_voice_conversion_node(&node_id, &sample, sr) {
                Ok(_) => self.last_error = None,
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
        self.voice_calibration_node_id = None;
        if let Some(op_id) = self.voice_calibration_op_id.take() {
            self.state.loading_tracker.finish(op_id);
        }
    }

    /// 完了した非同期声質キャリブレーションの結果を回収し、UI 更新が必要なら `true` を返す。
    pub(crate) fn poll_voice_calibration(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.voice_calibration_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(outcome) => {
                    self.voice_calibration_rx = None;
                    self.voice_calibration_node_id = None;
                    if let Some(op_id) = self.voice_calibration_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    match outcome.result {
                        Ok(baseline) => {
                            if let Some(bridge) = &mut self.bridge {
                                match bridge
                                    .apply_voice_conversion_calibration(&outcome.node_id, baseline)
                                {
                                    Ok(_) => self.last_error = None,
                                    Err(err) => self.last_error = Some(err.to_string()),
                                }
                            } else {
                                self.last_error = Some("Engine bridge is unavailable.".to_string());
                            }
                        }
                        Err(msg) => {
                            self.last_error = Some(msg);
                        }
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.voice_calibration_rx = None;
                    self.voice_calibration_node_id = None;
                    if let Some(op_id) = self.voice_calibration_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    self.last_error = Some(
                        "Voice calibration failed: background worker disconnected.".to_string(),
                    );
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// 3 秒分のキャリブレーション用正弦波サンプルを生成する。
    pub(crate) fn synthesize_calibration_sample(sample_rate_hz: u32) -> Vec<f32> {
        let n = (sample_rate_hz as usize) * 3;
        (0..n)
            .map(|i| {
                let t = i as f32 / sample_rate_hz as f32;
                0.4 * (std::f32::consts::TAU * 165.0 * t).sin()
            })
            .collect()
    }

    pub fn handle_request_microphone_access(&mut self) {
        let now_ms = self.now_ms();
        let op_id = self
            .state
            .loading_tracker
            .start("Requesting microphone access", now_ms, false);
        if let Some(bridge) = &mut self.bridge {
            let perm = bridge.request_microphone_access();
            if perm == MicrophonePermission::Authorized {
                self.preflight_status_message = None;
            }
        }
        self.state.loading_tracker.finish(op_id);
        self.refresh_preflight();
    }

    pub fn handle_request_system_audio_access(&mut self) {
        let now_ms = self.now_ms();
        let op_id =
            self.state
                .loading_tracker
                .start("Requesting system audio access", now_ms, false);
        if let Some(bridge) = &mut self.bridge {
            let perm = bridge.request_system_audio_access();
            if perm == SystemAudioPermission::Authorized {
                self.preflight_status_message = None;
            }
        }
        self.state.loading_tracker.finish(op_id);
        self.refresh_preflight();
    }

    pub fn handle_open_microphone_settings(&mut self) {
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.open_microphone_settings()
        {
            self.preflight_status_message = Some(err);
        }
    }

    pub fn handle_open_system_audio_settings(&mut self) {
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.open_system_audio_settings()
        {
            self.preflight_status_message = Some(err);
        }
    }

    pub(super) fn render_preflight_banner(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut warn_box = div()
            .p_2()
            .rounded_sm()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(ACCENT_AMBER))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(ACCENT_AMBER))
                            .child("Preflight Warnings"),
                    )
                    .child(
                        pill_button("preflight-refresh", "Refresh", false)
                            .debug_selector(|| "preflight-refresh".to_string())
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.preflight_status_message = None;
                                this.refresh_preflight();
                                cx.notify();
                            })),
                    ),
            );

        let op_in_progress = self.is_driver_operation_in_progress();
        for (idx, warning) in self.preflight_report.warnings.iter().enumerate() {
            let action_btn =
                match warning {
                    PreflightWarning::DriverNotInstalled => Some(if op_in_progress {
                        pill_button_disabled(format!("preflight-action-{idx}"), "Install Driver")
                    } else {
                        pill_button(format!("preflight-action-{idx}"), "Install Driver", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_install_or_update_driver();
                                cx.notify();
                            }))
                    }),
                    PreflightWarning::DriverProtocolMismatch { .. } => Some(if op_in_progress {
                        pill_button_disabled(format!("preflight-action-{idx}"), "Update Driver")
                    } else {
                        pill_button(format!("preflight-action-{idx}"), "Update Driver", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_install_or_update_driver();
                                cx.notify();
                            }))
                    }),
                    PreflightWarning::MicrophonePermissionNotAuthorized(
                        MicrophonePermission::NotDetermined,
                    ) => Some(
                        pill_button(format!("preflight-action-{idx}"), "Request Access", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_request_microphone_access();
                                cx.notify();
                            })),
                    ),
                    PreflightWarning::MicrophonePermissionNotAuthorized(_) => Some(
                        pill_button(
                            format!("preflight-action-{idx}"),
                            "Open System Settings",
                            false,
                        )
                        .on_click(cx.listener(
                            |this, _ev: &ClickEvent, _window, cx| {
                                this.handle_open_microphone_settings();
                                cx.notify();
                            },
                        )),
                    ),
                    PreflightWarning::SystemAudioPermissionNotAuthorized(
                        SystemAudioPermission::NotDetermined,
                    ) => Some(
                        pill_button(format!("preflight-action-{idx}"), "Request Access", true)
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _window, cx| {
                                this.handle_request_system_audio_access();
                                cx.notify();
                            })),
                    ),
                    PreflightWarning::SystemAudioPermissionNotAuthorized(_) => Some(
                        pill_button(
                            format!("preflight-action-{idx}"),
                            "Open System Settings",
                            false,
                        )
                        .on_click(cx.listener(
                            |this, _ev: &ClickEvent, _window, cx| {
                                this.handle_open_system_audio_settings();
                                cx.notify();
                            },
                        )),
                    ),
                    PreflightWarning::PipeWireUnavailable { .. } => None,
                };

            let mut item = div().flex().flex_col().gap_1().child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(format_preflight_warning_for_gui(self.platform, warning)),
            );
            if let Some(btn) = action_btn {
                item = item.child(div().flex().flex_row().child(btn));
            }
            warn_box = warn_box.child(item);
        }

        if let Some(status) = &self.preflight_status_message {
            warn_box = warn_box.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(status.clone()),
            );
        }

        warn_box
    }

    /// Returns the label for the right-pane toggle button in the top bar (ADR 0048, ADR 0075).
    #[must_use]
    pub fn right_pane_toggle_label(&self) -> &'static str {
        right_pane_toggle_presentation(self.state.right_pane_collapsed).1
    }

    /// Returns a reference to the engine bridge, if initialized.
    #[must_use]
    pub fn bridge(&self) -> Option<&GuiEngineBridge> {
        self.bridge.as_ref()
    }

    /// Returns a mutable reference to the engine bridge, if initialized.
    pub fn bridge_mut(&mut self) -> Option<&mut GuiEngineBridge> {
        self.bridge.as_mut()
    }

    pub fn push_waveform_bucket_for_test(&mut self, bucket: WaveformBucket) -> bool {
        self.producer.push(bucket)
    }

    #[doc(hidden)]
    pub fn detach_bridge_for_test(&mut self) {
        self.bridge = None;
    }

    #[doc(hidden)]
    pub fn set_bridge_for_test(&mut self, bridge: GuiEngineBridge) {
        self.bridge = Some(bridge);
    }

    /// テスト向けに同期フォールバック実行を切り替える。
    pub fn set_sync_voice_calibration_for_test(&mut self, enabled: bool) {
        self.sync_voice_calibration = enabled;
    }

    /// テスト向けに非同期キャリブレーションの開始状態と受信チャネルを注入する。
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_voice_calibration_rx_for_test(
        &mut self,
        node_id: String,
        rx: std::sync::mpsc::Receiver<VoiceCalibrationOutcome>,
    ) {
        let now_ms = self.now_ms();
        if let Some(old_op_id) = self.voice_calibration_op_id.take() {
            self.state.loading_tracker.finish(old_op_id);
        }
        let op_id = self
            .state
            .loading_tracker
            .start("Calibrating voice baseline", now_ms, false);
        self.voice_calibration_op_id = Some(op_id);
        self.voice_calibration_node_id = Some(node_id);
        self.voice_calibration_rx = Some(rx);
    }

    /// テスト向けに非同期録音フォルダ選択の開始状態と受信チャネルを注入する。
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_recording_folder_picker_rx_for_test(
        &mut self,
        rx: std::sync::mpsc::Receiver<Option<String>>,
    ) {
        let now_ms = self.now_ms();
        if let Some(old_op_id) = self.recording_folder_picker_op_id.take() {
            self.state.loading_tracker.finish(old_op_id);
        }
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing recording folder", now_ms, false);
        self.recording_folder_picker_op_id = Some(op_id);
        self.recording_folder_picker_rx = Some(rx);
    }

    /// テスト向けに非同期アセットフォルダ選択の開始状態と受信チャネルを注入する (ADR 0128)。
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_asset_folder_picker_rx_for_test(
        &mut self,
        rx: std::sync::mpsc::Receiver<Option<String>>,
    ) {
        let now_ms = self.now_ms();
        if let Some(old_op_id) = self.asset_folder_picker_op_id.take() {
            self.state.loading_tracker.finish(old_op_id);
        }
        let op_id = self
            .state
            .loading_tracker
            .start("Choosing asset folder", now_ms, false);
        self.asset_folder_picker_op_id = Some(op_id);
        self.asset_folder_picker_rx = Some(rx);
    }

    pub fn graph_node_param_for_test(&self, node_id: &str, key: &str) -> Option<f64> {
        self.bridge
            .as_ref()?
            .config()
            .graph
            .as_ref()?
            .nodes
            .iter()
            .find(|n| n.id == node_id)?
            .params
            .get(key)
            .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
    }

    pub fn tick_waveform(&mut self) -> bool {
        voxid::profile_scope!(voxid::profiler::span::SPAN_GUI_TICK_WAVEFORM);
        let waveforms_visible = self.state.center_pane_mode.is_waveform_visible();
        let mut got_real = false;
        if let Some(bridge) = &mut self.bridge {
            bridge.drain_waveform_buckets(|bucket| {
                got_real = true;
                let _ = self.producer.push(bucket);
            });
        }

        let mut drained_any = got_real;
        let frozen = self.state.frozen;
        while let Some(bucket) = self.consumer.pop() {
            drained_any = true;
            if !frozen {
                self.state
                    .histories
                    .entry(bucket.channel_id)
                    .or_insert_with(|| TrackWaveformHistory::new(bucket.channel_id))
                    .push_bucket(bucket);
            }
        }
        if drained_any {
            return !frozen && waveforms_visible;
        }

        if self.trial_banner.target != RuntimeTarget::BrowserDemo {
            return false;
        }

        self.sim_seq = self.sim_seq.wrapping_add(1);
        let t = self.sim_seq as f32 * 0.12;
        let mut pushed_sim = false;
        for ch in &self.state.channels {
            if !ch.enabled {
                continue;
            }
            pushed_sim = true;
            let phase = t + ch.id.0 as f32 * 0.7;
            let amp = (phase.sin() * 0.5 + 0.5) * 0.55 + 0.05;
            let amp_r = ((phase + 0.4).cos() * 0.5 + 0.5) * 0.5 + 0.05;
            let db_approx = 20.0 * amp.max(1e-4).log10();
            let _ = self.producer.push(WaveformBucket {
                channel_id: ch.id,
                seq: self.sim_seq,
                peak_l_linear: amp,
                peak_r_linear: amp_r,
                rms_l_linear: amp * 0.65,
                rms_r_linear: amp_r * 0.65,
                true_peak_dbtp: db_approx,
                lufs_momentary: db_approx - 3.0,
                clipped: false,
            });
        }
        self.state.drain_waveform_ring(&mut self.consumer);
        !self.state.frozen && pushed_sim && waveforms_visible
    }

    pub(super) fn cycle_snapshot(&mut self) {
        if self.state.snapshots.is_empty() {
            return;
        }
        let cur = self
            .state
            .snapshots
            .iter()
            .position(|s| s == &self.state.active_snapshot)
            .unwrap_or(0);
        let next = (cur + 1) % self.state.snapshots.len();
        let target = self.state.snapshots[next].clone();
        if let Some(bridge) = &mut self.bridge
            && let Err(err) = bridge.switch_snapshot(&target.0)
        {
            self.last_error = Some(err.to_string());
            return;
        }
        self.state.switch_snapshot(target);
    }

    pub(super) fn cycle_profile(&mut self) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        bridge.refresh_profiles();
        let profiles = bridge.profiles().to_vec();
        if profiles.is_empty() {
            return;
        }
        let active = bridge.active_profile_id();
        let cur = active
            .and_then(|id| profiles.iter().position(|p| p.id == id))
            .map_or(0, |idx| (idx + 1) % profiles.len());
        let target_id = profiles[cur].id.clone();
        match bridge.switch_profile(&target_id) {
            Ok(_) => {
                self.sync_desired_from_bridge();
                self.refresh_group_sync_conflicts_on_load();
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    pub fn open_picker(&mut self, kind: PickerKind) {
        if let Some(bridge) = &mut self.bridge
            && let Ok(snap) = bridge.refresh_catalog()
        {
            self.catalog_snapshot = snap;
        }
        if !self.can_open_non_confirmation_overlay() {
            return;
        }
        self.close_all_context_menus();
        self.picker_search_query.clear();
        self.picker_scroll_handle
            .set_offset(point(px(0.0), px(0.0)));
        self.active_picker = Some(kind);
        self.ui.set_active_picker(Some(kind));
    }

    pub(crate) fn handle_picker_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.active_picker.is_none() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                self.close_picker();
                cx.stop_propagation();
                cx.notify();
            }
            "backspace" => {
                self.picker_search_query.pop();
                cx.notify();
            }
            "space" => {
                self.picker_search_query.push(' ');
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    self.picker_search_query.push_str(ch);
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn toggle_picker(&mut self, kind: PickerKind) {
        if self.active_picker == Some(kind) {
            self.close_picker();
            return;
        }
        self.active_picker_replace_channel = None;
        self.open_picker(kind);
    }

    pub(crate) fn render_io_picker_buttons(
        &self,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                pill_button_with_icon(
                    format!("{id_prefix}-add-in"),
                    render_svg_icon(
                        IconKind::Plus,
                        ICON_SIZE_SM_PX,
                        if self.active_picker == Some(PickerKind::InputSource) {
                            TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        },
                    ),
                    "Input",
                    self.active_picker == Some(PickerKind::InputSource),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_picker(PickerKind::InputSource);
                    window.focus(&this.picker_focus, cx);
                    cx.notify();
                })),
            )
            .child(
                pill_button_with_icon(
                    format!("{id_prefix}-add-out"),
                    render_svg_icon(
                        IconKind::Plus,
                        ICON_SIZE_SM_PX,
                        if self.active_picker == Some(PickerKind::OutputTarget) {
                            TEXT_ON_ACCENT
                        } else {
                            TEXT_PRIMARY
                        },
                    ),
                    "Output",
                    self.active_picker == Some(PickerKind::OutputTarget),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_picker(PickerKind::OutputTarget);
                    window.focus(&this.picker_focus, cx);
                    cx.notify();
                })),
            )
    }

    pub fn add_picked_input(
        &mut self,
        name: &str,
        source_kind: InputSourceKind,
        driver_device: Option<String>,
        app_selector: Option<AppAudioSelector>,
    ) {
        if let Some(replace_cid) = self.active_picker_replace_channel
            && let Some(input_id) = self
                .desired_config
                .inputs
                .get(replace_cid.0 as usize)
                .map(|d| d.id.clone())
        {
            if self.dispatch_action(StateAction::SetInputDriverDevice {
                id: input_id,
                name: Some(name.to_string()),
                driver_device,
            }) {
                let _ = self.dispatch_effect(BridgeEffect::SaveConfigNow);
                self.state.selected_target = Some(SelectionTarget::Channel(replace_cid));
            }
            self.close_picker();
            return;
        }
        if let Some(bridge) = &mut self.bridge {
            let (str_id, _) = bridge.next_unique_input_id();
            if let Err(err) = bridge.add_input_from_source(
                &str_id,
                name,
                source_kind,
                driver_device,
                app_selector,
            ) {
                self.last_error = Some(err.to_string());
                return;
            }
            self.sync_desired_from_bridge();
            if let Some(cid) = self
                .desired_config
                .inputs
                .iter()
                .position(|d| d.id == str_id)
                .map(|idx| ChannelId(idx as u32))
            {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            self.drain_bridge_warnings();
            self.close_picker();
            return;
        }
        self.add_new_channel(IoDirection::Input);
        self.close_picker();
    }

    pub fn add_picked_file_input(
        &mut self,
        name: &str,
        source_kind: InputSourceKind,
        default_path: &str,
        auto_play: bool,
    ) {
        if let Some(bridge) = &mut self.bridge {
            let (str_id, _) = bridge.next_unique_input_id();
            if let Err(err) =
                bridge.add_file_audio_input(&str_id, name, source_kind, default_path, auto_play)
            {
                self.last_error = Some(err.to_string());
                return;
            }
            if source_kind == InputSourceKind::LoopAudio {
                self.file_loop_playing.insert(str_id.clone(), auto_play);
            }
            self.sync_desired_from_bridge();
            if let Some(cid) = self
                .desired_config
                .inputs
                .iter()
                .position(|d| d.id == str_id)
                .map(|idx| ChannelId(idx as u32))
            {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            self.drain_bridge_warnings();
            self.close_picker();
            return;
        }
        self.add_new_channel(IoDirection::Input);
        self.close_picker();
    }

    pub(super) fn add_se_queue_input_inner(
        &mut self,
        queue_id: Option<&str>,
        name: Option<&str>,
        close_picker: bool,
    ) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        match bridge.add_se_queue_input(queue_id, name) {
            Ok(new_id) => {
                self.sync_desired_from_bridge();
                if let Some(pos) = self
                    .desired_config
                    .inputs
                    .iter()
                    .position(|d| d.id == new_id)
                {
                    self.state.selected_target =
                        Some(SelectionTarget::Channel(ChannelId(pos as u32)));
                }
                self.last_error = None;
                if close_picker {
                    self.close_picker();
                } else {
                    self.se_panel_collapsed = false;
                    self.persist_ui_layout();
                }
                let _ = self.refresh_se_queue_statuses();
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Adds or links an `SeQueue` input from the input source picker and closes the picker (ADR 0076).
    pub fn add_se_queue_from_picker(&mut self, queue_id: Option<&str>, name: Option<&str>) {
        self.add_se_queue_input_inner(queue_id, name, true);
    }

    /// Creates and links a default `SeQueue` input from the bottom SE deck (ADR 0076).
    pub fn add_se_queue_from_deck(&mut self) {
        self.add_se_queue_input_inner(None, None, false);
    }

    /// Adds one virtual input and one virtual output as separate unidirectional devices
    /// with a single undo snapshot and no automatic routing edges (root ADR 0221).
    ///
    /// Returns `false` without closing the picker when replace mode is active or when
    /// validation/commit fails (recording `self.last_error` on failure).
    pub fn add_virtual_io_pair(&mut self) -> bool {
        if self.active_picker_replace_channel.is_some() {
            return false;
        }
        if let Some(bridge) = &mut self.bridge {
            let prev = self.desired_config.clone();
            let (in_id, _out_id) = match bridge.add_virtual_io_pair() {
                Ok(ids) => ids,
                Err(err) => {
                    self.last_error = Some(err.to_string());
                    return false;
                }
            };
            self.sync_desired_from_bridge();
            if prev != self.desired_config {
                self.push_config_undo(prev);
            }
            if let Some(cid) = self
                .desired_config
                .inputs
                .iter()
                .position(|d| d.id == in_id)
                .map(|idx| ChannelId(idx as u32))
            {
                self.state.selected_target = Some(SelectionTarget::Channel(cid));
            }
            self.last_error = None;
            self.drain_bridge_warnings();
            self.close_picker();
            return true;
        }

        let (in_id, _) = crate::bridge::next_unique_input_id_in(&self.desired_config);
        let (out_id, _) = crate::bridge::next_unique_output_id_in(&self.desired_config);
        let (in_name, out_name) =
            crate::bridge::next_unique_virtual_io_pair_names_in(&self.desired_config);
        let next = match voxid::catalog::add_input_from_catalog(
            &self.desired_config,
            &self.catalog_snapshot,
            &in_id,
            &in_name,
            InputSourceKind::Virtual,
            None,
            None,
        ) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.last_error = Some(err.to_string());
                return false;
            }
        };
        let mut next = match voxid::catalog::add_output_from_catalog(
            &next,
            &self.catalog_snapshot,
            &out_id,
            &out_name,
            OutputTargetKind::Virtual,
            None,
        ) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.last_error = Some(err.to_string());
                return false;
            }
        };
        if let Some(ref mut g) = next.graph {
            crate::bridge::ensure_virtual_io_pair_graph_nodes(
                g, &in_id, &in_name, &out_id, &out_name,
            );
        }
        if self.commit_config_snapshot(next, true).is_err() {
            return false;
        }
        if let Some(cid) = self
            .desired_config
            .inputs
            .iter()
            .position(|d| d.id == in_id)
            .map(|idx| ChannelId(idx as u32))
        {
            self.state.selected_target = Some(SelectionTarget::Channel(cid));
        }
        self.close_picker();
        true
    }

    /// Returns visible option labels in `PickerKind::InputSource` for the current search query (ADR 0076).
    #[must_use]
    pub fn input_picker_visible_labels(&self) -> Vec<String> {
        let query = self.picker_search_query.trim().to_ascii_lowercase();
        let matches_query = |label: &str| -> bool {
            query.is_empty() || label.to_ascii_lowercase().contains(&query)
        };
        let mut labels = Vec::new();
        if matches_query(VIRTUAL_INPUT_PICKER_LABEL) {
            labels.push(VIRTUAL_INPUT_PICKER_LABEL.to_string());
        }
        if self.active_picker_replace_channel.is_none() && matches_virtual_io_pair_query(&query) {
            labels.push(VIRTUAL_IO_PAIR_PICKER_LABEL.to_string());
        }
        let caps = self.catalog_snapshot.capabilities;
        let is_browser = self.trial_banner.is_native_only_disabled();
        if !is_browser && caps.supports_physical_inputs {
            for dev in &self.catalog_snapshot.physical_inputs {
                let label = format!("{} ({} Hz)", dev.name, dev.sample_rate_hz);
                if matches_query(&label) {
                    labels.push(label);
                }
            }
        }
        if !is_browser && caps.supports_application_audio {
            for app in &self.catalog_snapshot.applications {
                let label = format!("{} (PID {})", app.name, app.pid);
                if matches_query(&label) {
                    labels.push(label);
                }
            }
        }
        if !is_browser
            && caps.supports_system_audio
            && self.catalog_snapshot.system_audio_available
            && matches_query("System Audio (Loopback)")
        {
            labels.push("System Audio (Loopback)".to_string());
        }
        if matches_query("Loop Audio (BGM)") {
            labels.push("Loop Audio (BGM)".to_string());
        }
        if matches_query("Foley / One-Shot Audio (SFX)") {
            labels.push("Foley / One-Shot Audio (SFX)".to_string());
        }
        if matches_query("SE Queue (SFX / Foley)") || matches_query("+ New SE Queue (SFX / Foley)")
        {
            labels.push("+ New SE Queue (SFX / Foley)".to_string());
        }
        if let Some(bridge) = self.bridge.as_ref() {
            for q in bridge.unlinked_se_queues() {
                let label = format!("Connect SE Queue: {}", q.name);
                if matches_query("SE Queue (SFX / Foley)") || matches_query(&label) {
                    labels.push(label);
                }
            }
        }
        labels
    }

    /// Returns visible option labels in `PickerKind::OutputTarget` for the current search query (root ADR 0221).
    #[must_use]
    pub fn output_picker_visible_labels(&self) -> Vec<String> {
        let query = self.picker_search_query.trim().to_ascii_lowercase();
        let matches_query = |label: &str| -> bool {
            query.is_empty() || label.to_ascii_lowercase().contains(&query)
        };
        let mut labels = Vec::new();
        if matches_query(VIRTUAL_OUTPUT_PICKER_LABEL) {
            labels.push(VIRTUAL_OUTPUT_PICKER_LABEL.to_string());
        }
        if self.active_picker_replace_channel.is_none() && matches_virtual_io_pair_query(&query) {
            labels.push(VIRTUAL_IO_PAIR_PICKER_LABEL.to_string());
        }
        let caps = self.catalog_snapshot.capabilities;
        let is_browser = self.trial_banner.is_native_only_disabled();
        if !is_browser && caps.supports_physical_outputs {
            for dev in &self.catalog_snapshot.physical_outputs {
                let label = format!("{} ({} Hz)", dev.name, dev.sample_rate_hz);
                if matches_query(&label) {
                    labels.push(label);
                }
            }
        }
        labels
    }

    pub(super) fn input_source_info(
        &self,
        cid: ChannelId,
    ) -> Option<(String, InputSourceKind, Option<String>)> {
        let bridge = self.bridge.as_ref()?;
        let dev = bridge.config().inputs.get(cid.0 as usize)?;
        Some((
            dev.id.clone(),
            dev.source_kind,
            dev.audio_file.as_ref().map(|f| f.path.clone()),
        ))
    }

    pub(super) fn probe_os_output_mute_state(backend: &dyn OsOutputMuteBackend) -> (bool, bool) {
        let Some(uid) = backend.default_output_uid() else {
            return (false, false);
        };
        if !backend.is_mute_settable(&uid) {
            return (false, false);
        }
        match backend.get_mute(&uid) {
            Ok(muted) => (muted, true),
            Err(_) => (false, false),
        }
    }

    /// Replaces the OS output mute backend (for unit/GUI tests) and refreshes state.
    pub fn set_os_output_mute_backend_for_test(&mut self, backend: Box<dyn OsOutputMuteBackend>) {
        let (muted, supported) = Self::probe_os_output_mute_state(backend.as_ref());
        self.os_output_mute_backend = backend;
        self.os_output_muted = muted;
        self.os_output_mute_supported = supported;
        self.os_output_mute_guard.clear();
    }

    /// Returns the label and active state for the top-bar `OS Mute` toggle (ADR 0132, ADR 0135).
    pub fn os_output_mute_presentation(&self) -> (&'static str, bool) {
        if self.os_mute_tap_fallback.active {
            ("OS Mute (Tap)", true)
        } else if self.os_output_muted {
            ("OS Mute: ON", true)
        } else {
            ("OS Mute", false)
        }
    }

    /// Returns whether the top-bar status indicator is in the `DEGRADED` state.
    pub fn is_top_bar_degraded(&self) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(GuiEngineBridge::is_audio_degraded)
            || (self.state.audio_status.running && self.last_error.is_some())
    }

    pub(super) fn restore_os_mute_tap_fallback(&mut self) {
        if !self.os_mute_tap_fallback.active {
            return;
        }
        let previous_states = std::mem::take(&mut self.os_mute_tap_fallback.previous_states);
        self.os_mute_tap_fallback.active = false;
        let mut first_err = None;
        if let Some(bridge) = &mut self.bridge {
            for (cid, prev_muted) in previous_states {
                if let Err(err) = bridge.set_system_audio_mute_direct(cid, prev_muted)
                    && first_err.is_none()
                {
                    first_err = Some(err.to_string());
                }
            }
            self.sync_desired_from_bridge();
        }
        self.last_error = first_err;
    }

    pub(super) fn has_active_system_audio_input(&self) -> bool {
        self.bridge.as_ref().is_some_and(|b| {
            b.config()
                .inputs
                .iter()
                .any(|dev| dev.source_kind == InputSourceKind::SystemAudio && dev.enabled)
        })
    }

    pub(super) fn try_enable_os_mute_tap_fallback(&mut self, unsupported_msg: String) {
        let sys_channels: Vec<(ChannelId, bool)> = self
            .bridge
            .as_ref()
            .map(|b| {
                b.config()
                    .inputs
                    .iter()
                    .enumerate()
                    .filter(|(_, dev)| {
                        dev.source_kind == InputSourceKind::SystemAudio && dev.enabled
                    })
                    .map(|(idx, dev)| (ChannelId(idx as u32), dev.mute_system_output))
                    .collect()
            })
            .unwrap_or_default();
        if sys_channels.is_empty() {
            self.last_error = Some(unsupported_msg);
            return;
        }
        let Some(bridge) = &mut self.bridge else {
            self.last_error = Some(unsupported_msg);
            return;
        };
        let mut applied: Vec<(ChannelId, bool)> = Vec::with_capacity(sys_channels.len());
        for &(cid, prev_muted) in &sys_channels {
            if let Err(err) = bridge.set_system_audio_mute_direct(cid, true) {
                let mut msg = err.to_string();
                for &(rev_cid, rev_prev) in applied.iter().rev() {
                    if let Err(rb_err) = bridge.set_system_audio_mute_direct(rev_cid, rev_prev) {
                        msg.push_str(&format!(
                            "; rollback failed for channel {}: {rb_err}",
                            rev_cid.0
                        ));
                    }
                }
                self.sync_desired_from_bridge();
                self.last_error = Some(msg);
                return;
            }
            applied.push((cid, prev_muted));
        }
        self.sync_desired_from_bridge();
        self.os_mute_tap_fallback = OsMuteTapFallbackGuard {
            active: true,
            previous_states: sys_channels,
        };
        self.last_error = None;
    }

    /// Toggles OS output muting: prefers `Mute OS Direct` (`CATapMuted`) on enabled `SystemAudio`
    /// inputs when any enabled `SystemAudio` input is present and hardware mute is not already active,
    /// and otherwise toggles the OS default output device (`kAudioDevicePropertyMute`) with
    /// automatic fallback to `Mute OS Direct` on unsupported devices (ADR 0132, ADR 0135, ADR 0150, ADR 0154).
    pub fn toggle_os_output_mute(&mut self) {
        if self.os_mute_tap_fallback.active {
            self.restore_os_mute_tap_fallback();
            return;
        }
        let has_system_audio = self.has_active_system_audio_input();
        if !self.os_output_muted && has_system_audio {
            self.try_enable_os_mute_tap_fallback(
                "No System Audio input available for Mute OS Direct".to_string(),
            );
            return;
        }
        let Some(uid) = self.os_output_mute_backend.default_output_uid() else {
            self.os_output_mute_supported = false;
            self.try_enable_os_mute_tap_fallback(
                "No OS default output device available".to_string(),
            );
            return;
        };
        if !self.os_output_mute_backend.is_mute_settable(&uid) {
            self.os_output_mute_supported = false;
            self.try_enable_os_mute_tap_fallback(format!(
                "OS default output device `{uid}` does not support mute control (use Mute OS Direct on System Audio instead)"
            ));
            return;
        }
        let current_muted = match self.os_output_mute_backend.get_mute(&uid) {
            Ok(m) => m,
            Err(err) => {
                self.last_error = Some(err);
                return;
            }
        };
        let target_muted = !current_muted;
        if let Err(err) = self.os_output_mute_backend.set_mute(&uid, target_muted) {
            self.last_error = Some(err);
            return;
        }
        self.os_output_muted = target_muted;
        self.os_output_mute_supported = true;
        self.last_error = None;
        if target_muted {
            if !self.os_output_mute_guard.voxid_applied_mute {
                self.os_output_mute_guard
                    .record_applied_mute(uid, current_muted);
            }
        } else {
            self.os_output_mute_guard.clear();
        }
    }

    /// Restores the OS default output mute state (and any active tap fallback) on clean exit.
    pub fn restore_os_output_mute_on_exit(&mut self) {
        self.os_output_mute_guard
            .restore(self.os_output_mute_backend.as_ref());
        self.restore_os_mute_tap_fallback();
    }

    /// Returns whether `mute_system_output` (`CATapMuted`) is enabled for the given input channel.
    pub fn is_system_audio_mute_direct(&self, cid: ChannelId) -> bool {
        self.bridge
            .as_ref()
            .and_then(|b| b.config().inputs.get(cid.0 as usize))
            .is_some_and(|dev| dev.mute_system_output)
    }

    /// Toggles `mute_system_output` (`CATapMuted`) for a `SystemAudio` input channel.
    pub fn toggle_system_audio_mute_direct(&mut self, cid: ChannelId) {
        let next = !self.is_system_audio_mute_direct(cid);
        if let Some(bridge) = &mut self.bridge {
            match bridge.set_system_audio_mute_direct(cid, next) {
                Ok(()) => {
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                }
            }
        }
    }

    pub(super) fn trigger_one_shot_channel(&mut self, cid: ChannelId) {
        let Some((id, _, _)) = self.input_source_info(cid) else {
            return;
        };
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.trigger_one_shot(&id) {
                self.last_error = Some(err.to_string());
            } else {
                self.last_error = None;
            }
        }
    }

    pub(super) fn stop_file_channel(&mut self, cid: ChannelId) {
        let Some((id, _, _)) = self.input_source_info(cid) else {
            return;
        };
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.stop_file_source(&id) {
                self.last_error = Some(err.to_string());
            } else {
                self.file_loop_playing.insert(id, false);
                self.last_error = None;
            }
        }
    }

    pub(super) fn toggle_loop_channel(&mut self, cid: ChannelId) {
        let Some((id, _, _)) = self.input_source_info(cid) else {
            return;
        };
        let next_playing = !self.file_loop_playing.get(&id).copied().unwrap_or(false);
        if let Some(bridge) = &mut self.bridge {
            if let Err(err) = bridge.set_loop_playing(&id, next_playing) {
                self.last_error = Some(err.to_string());
            } else {
                self.file_loop_playing.insert(id, next_playing);
                self.last_error = None;
            }
        }
    }

    pub fn toggle_file_loop_mode(&mut self, cid: ChannelId, loop_enabled: bool) {
        let Some((id, _, _)) = self.input_source_info(cid) else {
            return;
        };
        if let Some(bridge) = &mut self.bridge {
            match bridge.set_file_playback_loop_enabled(&id, loop_enabled) {
                Ok(()) => {
                    self.file_loop_playing.insert(id, loop_enabled);
                    self.sync_desired_from_bridge();
                    self.last_error = None;
                }
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Toggles a `LoopAudio` channel between `Bgm` and `Foley` roles (ADR 0213).
    pub fn toggle_loop_audio_role(&mut self, cid: ChannelId) {
        let Some((id, kind, _)) = self.input_source_info(cid) else {
            return;
        };
        if kind != InputSourceKind::LoopAudio {
            return;
        }
        let current_role = self
            .desired_config
            .inputs
            .iter()
            .find(|d| d.id == id)
            .and_then(|d| d.loop_audio_role())
            .unwrap_or(voxid::config::LoopAudioRole::Bgm);
        let next_role = match current_role {
            voxid::config::LoopAudioRole::Bgm => voxid::config::LoopAudioRole::Foley,
            voxid::config::LoopAudioRole::Foley => voxid::config::LoopAudioRole::Bgm,
        };
        let prev = self.desired_config.clone();
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        match bridge.set_loop_audio_role(&id, next_role) {
            Ok(()) => {
                self.file_loop_playing.insert(id.clone(), false);
                self.sync_desired_from_bridge();
                if prev != self.desired_config {
                    self.push_config_undo(prev);
                }
                match next_role {
                    voxid::config::LoopAudioRole::Foley => {
                        // AudioGraph::rebuild_from_config recreates bgm_deck stopped.
                        self.bgm_playing = false;
                    }
                    voxid::config::LoopAudioRole::Bgm => {
                        if self.bgm_selected_track_id.is_none() {
                            self.bgm_selected_track_id = Some(id);
                        }
                    }
                }
                self.last_error = None;
            }
            Err(err) => self.last_error = Some(err.to_string()),
        }
    }

    pub fn start_asset_scan(&mut self) {
        let now_ms = self.now_ms();
        if let Some(prev_op) = self.asset_scan_op_id.take() {
            self.state.loading_tracker.finish(prev_op);
        }
        let op_id = self
            .state
            .loading_tracker
            .start("Scanning audio assets...", now_ms, false);
        self.asset_scan_op_id = Some(op_id);

        let generation = self.asset_scan_generation;
        let (base_dir, library, options) = self
            .bridge
            .as_ref()
            .map(GuiEngineBridge::asset_scan_spec)
            .unwrap_or_else(|| {
                (
                    None,
                    AudioAssetLibraryConfig::default(),
                    AssetScanOptions::default(),
                )
            });

        #[cfg(not(target_family = "wasm"))]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            self.asset_scan_rx = Some(rx);
            std::thread::spawn(move || {
                let catalog = AudioAssetCatalog::scan_from_config_dir(
                    base_dir.as_deref(),
                    &library,
                    &options,
                );
                let _ = tx.send((generation, catalog));
            });
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = generation;
            self.asset_catalog =
                AudioAssetCatalog::scan_from_config_dir(base_dir.as_deref(), &library, &options);
            self.state.loading_tracker.finish(op_id);
            self.asset_scan_op_id = None;
        }
    }

    pub fn poll_asset_scan(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        if let Some(rx) = &self.asset_scan_rx
            && let Ok((generation, mut catalog)) = rx.try_recv()
        {
            if let Some(op_id) = self.asset_scan_op_id.take() {
                self.state.loading_tracker.finish(op_id);
            }
            self.asset_scan_rx = None;
            if generation != self.asset_scan_generation {
                return false;
            }
            Self::apply_pending_recorded_paths(&self.pending_recorded_paths, &mut catalog);
            self.asset_catalog = catalog;
            return true;
        }
        false
    }

    pub fn start_external_asset_import(
        &mut self,
        explicit_category: Option<AudioAssetCategory>,
        paths: Vec<PathBuf>,
    ) {
        if paths.is_empty() {
            return;
        }
        let category = crate::bridge::resolve_external_drop_category(
            explicit_category,
            self.asset_filter.category,
        );
        let now_ms = self.now_ms();
        if let Some(prev_op) = self.asset_import_op_id.take() {
            self.state.loading_tracker.finish(prev_op);
        }
        let op_id =
            self.state
                .loading_tracker
                .start("Importing dropped audio assets...", now_ms, false);
        self.asset_import_op_id = Some(op_id);
        self.asset_import_status = None;

        #[cfg(not(target_family = "wasm"))]
        {
            let Some(bridge) = &self.bridge else {
                self.state.loading_tracker.finish(op_id);
                self.asset_import_op_id = None;
                return;
            };
            let config_path = bridge.config_path().to_path_buf();
            let (base_dir, library, options) = bridge.asset_scan_spec();
            let (tx, rx) = std::sync::mpsc::channel();
            self.asset_import_rx = Some(rx);
            std::thread::spawn(move || {
                let result = voxid::fs::import_external_assets(
                    &config_path,
                    &library.asset_dirs,
                    category,
                    &paths,
                )
                .map_err(|e| e.to_string());
                let catalog = AudioAssetCatalog::scan_from_config_dir(
                    base_dir.as_deref(),
                    &library,
                    &options,
                );
                let _ = tx.send((result, catalog));
            });
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = category;
            self.state.loading_tracker.finish(op_id);
            self.asset_import_op_id = None;
            self.asset_import_status =
                Some("External file drop import is not supported in browser demo.".to_string());
        }
    }

    pub fn poll_external_asset_import(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        if let Some(rx) = &self.asset_import_rx
            && let Ok((result, mut catalog)) = rx.try_recv()
        {
            Self::apply_pending_recorded_paths(&self.pending_recorded_paths, &mut catalog);
            self.asset_catalog = catalog;
            if let Some(op_id) = self.asset_import_op_id.take() {
                self.state.loading_tracker.finish(op_id);
            }
            self.asset_import_rx = None;
            match result {
                Ok(report) => {
                    self.asset_import_status = format_import_skip_summary(&report);
                    self.last_error = None;
                }
                Err(err) => {
                    self.asset_import_status = Some(format!("Asset import failed: {err}"));
                }
            }
            return true;
        }
        false
    }

    pub(crate) fn register_manual_asset_from_form(&mut self) {
        let name = self.manual_asset_name.clone();
        let path = self.manual_asset_path.clone();
        let category = self.manual_asset_category;
        if let Some(bridge) = &mut self.bridge {
            match bridge.register_manual_asset(&name, &path, category) {
                Ok(()) => {
                    self.manual_asset_name.clear();
                    self.manual_asset_path.clear();
                    self.show_manual_asset_form = false;
                    self.active_asset_text_field = None;
                    self.last_error = None;
                    self.start_asset_scan();
                }
                Err(err) => {
                    self.last_error = Some(err.to_string());
                }
            }
        }
    }

    pub fn add_asset_to_input(&mut self, entry: &AudioAssetEntry, gid: Option<GroupId>) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let group_str_id = gid.and_then(|g| {
            bridge
                .config()
                .groups
                .get(g.0 as usize)
                .map(|gr| gr.id.clone())
        });
        match bridge.add_file_audio_input_from_asset(entry, group_str_id.as_deref(), None) {
            Ok(new_id) => {
                let (source_kind, auto_play) =
                    voxid::asset_catalog::resolve_drop_source_kind(entry.category, None);
                if source_kind == InputSourceKind::LoopAudio {
                    self.file_loop_playing.insert(new_id, auto_play);
                }
                self.sync_desired_from_bridge();
                if let Some(cid) = self
                    .desired_config
                    .inputs
                    .len()
                    .checked_sub(1)
                    .map(|idx| ChannelId(idx as u32))
                {
                    self.state.selected_target = Some(SelectionTarget::Channel(cid));
                }
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Adds an asset as a `LoopAudio` input, selects it on the BGM deck without auto-play,
    /// and pushes an undo snapshot on success (ADR 0209).
    pub fn add_asset_to_bgm_deck(&mut self, entry: &AudioAssetEntry) {
        let prev = self.desired_config.clone();
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        match bridge.add_bgm_track_from_asset(entry) {
            Ok(created_id) => {
                self.file_loop_playing.insert(created_id.clone(), false);
                self.sync_desired_from_bridge();
                if prev != self.desired_config {
                    self.push_config_undo(prev);
                }
                self.bgm_selected_track_id = Some(created_id);
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Adds an asset as a `LoopAudio` input with `role = Foley` and `auto_play = false`,
    /// keeping `bgm_selected_track_id` unchanged and pushing an undo snapshot on success (ADR 0213).
    pub fn add_asset_to_foley_loops(&mut self, entry: &AudioAssetEntry) {
        let prev = self.desired_config.clone();
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        match bridge.add_foley_loop_from_asset(entry) {
            Ok(created_id) => {
                self.file_loop_playing.insert(created_id, false);
                self.sync_desired_from_bridge();
                if prev != self.desired_config {
                    self.push_config_undo(prev);
                }
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    /// Registers an `SFX` or `Recorded` audio asset as a bottom SE pad button (ADR 0076).
    pub fn add_asset_as_se_button(&mut self, entry: &AudioAssetEntry) {
        let preferred = self.se_selected_queue_id.clone();
        self.add_asset_as_se_button_in_queue(entry, preferred.as_deref());
    }

    /// Registers an asset as an SE pad button targeting `preferred_queue_id` when enabled,
    /// expanding the SE deck without triggering playback and pushing an undo snapshot (ADR 0209).
    pub fn add_asset_as_se_button_in_queue(
        &mut self,
        entry: &AudioAssetEntry,
        preferred_queue_id: Option<&str>,
    ) {
        let prev = self.desired_config.clone();
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        match bridge.add_se_button_from_asset(entry, preferred_queue_id) {
            Ok(_) => {
                self.sync_desired_from_bridge();
                self.se_panel_collapsed = false;
                self.persist_ui_layout();
                if prev != self.desired_config {
                    self.push_config_undo(prev);
                }
                self.last_error = None;
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
            }
        }
    }

    fn resolve_oneshot_input_asset(&self, input_id: &str) -> Result<AudioAssetEntry, String> {
        let Some(entry) = self.bridge.as_ref().and_then(|b| {
            b.config()
                .inputs
                .iter()
                .find(|d| d.id == input_id && d.source_kind == InputSourceKind::OneShotAudio)
                .map(|d| {
                    (
                        d.name.clone(),
                        d.audio_file.as_ref().map(|f| f.path.clone()),
                    )
                })
        }) else {
            return Err(format!("OneShotAudio input `{input_id}` not found"));
        };
        let Some(path) = entry.1.filter(|p| !p.trim().is_empty()) else {
            return Err(format!(
                "OneShotAudio input `{input_id}` has no audio file configured"
            ));
        };
        Ok(AudioAssetEntry {
            id: input_id.to_string(),
            name: entry.0,
            path,
            category: AudioAssetCategory::Sfx,
            is_manual: false,
        })
    }

    #[cfg(not(target_family = "wasm"))]
    fn canonicalize_se_add_path(path: &str) -> PathBuf {
        let raw = std::path::Path::new(path);
        std::fs::canonicalize(raw).unwrap_or_else(|_| raw.to_path_buf())
    }

    #[cfg(not(target_family = "wasm"))]
    fn is_duplicate_pending_se_add(&self, candidate: &PendingSeAddRequest) -> bool {
        let candidate_path = Self::canonicalize_se_add_path(&candidate.asset.path);
        let matches_req = |existing: &PendingSeAddRequest| {
            existing.preferred_queue_id == candidate.preferred_queue_id
                && Self::canonicalize_se_add_path(&existing.asset.path) == candidate_path
        };
        self.se_add_in_flight.as_ref().is_some_and(matches_req)
            || self.se_add_queue.iter().any(matches_req)
    }

    #[cfg(not(target_family = "wasm"))]
    fn spawn_se_add_worker(&mut self, request: PendingSeAddRequest) {
        let (tx, rx) = std::sync::mpsc::channel();
        self.se_add_rx = Some(rx);
        self.se_add_in_flight = Some(request.clone());
        std::thread::spawn(move || {
            use voxid::file_source::AudioFileDecoder as _;
            let result = voxid::file_source::SymphoniaAudioDecoder
                .decode_stereo_48khz(std::path::Path::new(&request.asset.path))
                .map_err(|e| e.to_string());
            let _ = tx.send(SeAddDecodeOutcome { request, result });
        });
    }

    /// Starts adding an audio asset as an SE pad button without blocking the UI thread (ADR 0210).
    pub fn start_add_asset_as_se_button(&mut self, entry: &AudioAssetEntry) {
        let preferred = self.se_selected_queue_id.clone();
        self.start_add_asset_as_se_button_in_queue(entry, preferred);
    }

    /// Starts adding an audio asset as an SE pad button in `preferred_queue_id` asynchronously (ADR 0210).
    pub fn start_add_asset_as_se_button_in_queue(
        &mut self,
        entry: &AudioAssetEntry,
        preferred_queue_id: Option<String>,
    ) {
        #[cfg(target_family = "wasm")]
        {
            self.add_asset_as_se_button_in_queue(entry, preferred_queue_id.as_deref());
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let request = PendingSeAddRequest {
                asset: entry.clone(),
                preferred_queue_id,
            };
            if self.is_duplicate_pending_se_add(&request) {
                return;
            }
            if self.se_add_op_id.is_none() {
                let now_ms = self.now_ms();
                let op_id = self
                    .state
                    .loading_tracker
                    .start("Adding SE Pad...", now_ms, false);
                self.se_add_op_id = Some(op_id);
            }
            if self.se_add_in_flight.is_none() {
                self.spawn_se_add_worker(request);
            } else {
                self.se_add_queue.push_back(request);
            }
        }
    }

    /// Starts adding a `OneShotAudio` input's WAV source as an SE pad button asynchronously (ADR 0210).
    pub fn start_add_oneshot_input_as_se_button(&mut self, input_id: &str) {
        match self.resolve_oneshot_input_asset(input_id) {
            Ok(asset) => self.start_add_asset_as_se_button(&asset),
            Err(err) => self.last_error = Some(err),
        }
    }

    /// Polls the background SE pad decode worker and applies completed additions on the UI thread (ADR 0210).
    pub fn poll_se_add(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let outcome = match self
                .se_add_rx
                .as_ref()
                .map(std::sync::mpsc::Receiver::try_recv)
            {
                Some(Ok(outcome)) => outcome,
                Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                    self.se_add_rx = None;
                    self.se_add_in_flight = None;
                    self.last_error =
                        Some("background SE pad decoder disconnected unexpectedly".to_string());
                    if let Some(next_req) = self.se_add_queue.pop_front() {
                        self.spawn_se_add_worker(next_req);
                    } else if let Some(op_id) = self.se_add_op_id.take() {
                        self.state.loading_tracker.finish(op_id);
                    }
                    return true;
                }
                Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => return false,
            };

            self.se_add_rx = None;
            self.se_add_in_flight = None;

            match outcome.result {
                Ok(clip) => {
                    let prev = self.desired_config.clone();
                    if let Some(bridge) = &mut self.bridge {
                        match bridge.apply_predecoded_se_button(
                            &outcome.request.asset,
                            outcome.request.preferred_queue_id.as_deref(),
                            clip,
                        ) {
                            Ok(_) => {
                                self.sync_desired_from_bridge();
                                self.se_panel_collapsed = false;
                                self.persist_ui_layout();
                                if prev != self.desired_config {
                                    self.push_config_undo(prev);
                                }
                                self.last_error = None;
                            }
                            Err(err) => {
                                self.last_error = Some(err.to_string());
                            }
                        }
                    }
                }
                Err(err) => {
                    self.last_error = Some(err);
                }
            }

            if let Some(next_req) = self.se_add_queue.pop_front() {
                self.spawn_se_add_worker(next_req);
            } else if let Some(op_id) = self.se_add_op_id.take() {
                self.state.loading_tracker.finish(op_id);
            }
            true
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Returns `true` while an async SE pad addition is decoding or queued (ADR 0210).
    #[must_use]
    pub fn is_se_add_in_progress(&self) -> bool {
        self.se_add_in_flight.is_some() || !self.se_add_queue.is_empty()
    }

    /// Registers a `OneShotAudio` input's WAV source as a bottom SE pad button (ADR 0076).
    pub fn add_oneshot_input_as_se_button(&mut self, input_id: &str) {
        match self.resolve_oneshot_input_asset(input_id) {
            Ok(asset) => self.add_asset_as_se_button(&asset),
            Err(err) => self.last_error = Some(err),
        }
    }

    /// Triggers a `OneShotAudio` input by its string ID (ADR 0076).
    pub fn trigger_one_shot_by_id(&mut self, input_id: &str) {
        if let Some(ref mut bridge) = self.bridge {
            match bridge.trigger_one_shot(input_id) {
                Ok(()) => self.last_error = None,
                Err(err) => self.last_error = Some(err.to_string()),
            }
        }
    }

    /// Starts, switches, or stops the preview of `entry` (root ADR 0205, root ADR 0230).
    pub fn toggle_asset_preview(&mut self, entry: &AudioAssetEntry) {
        if let Some(prev_asset_id) = self.previewing_asset_input.take() {
            let _ = self.dispatch_effect(BridgeEffect::StopFoleyPreview);
            if prev_asset_id == entry.id {
                return;
            }
        }
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        if let Some(session) = &mut self.foley_editor {
            session.preview_playing = false;
        }
        match bridge.start_asset_preview(std::path::Path::new(&entry.path)) {
            Ok(()) => {
                self.previewing_asset_input = Some(entry.id.clone());
                self.last_error = None;
                self.apply_preview_events();
            }
            Err(message) => self.last_error = Some(message),
        }
    }

    /// Reflects a preview that ended in the daemon, and messages about it, in the `Play`
    /// buttons and `last_error` (root ADR 0230).
    pub(crate) fn apply_preview_events(&mut self) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let crate::bridge::PreviewEvents { ended, message } = bridge.take_preview_events();
        if ended {
            self.clear_preview_state();
        }
        if message.is_some() {
            self.last_error = message;
            self.preview_ui_dirty = true;
        }
    }

    pub(crate) fn clear_preview_state(&mut self) {
        self.previewing_asset_input = None;
        if let Some(session) = &mut self.foley_editor {
            session.preview_playing = false;
        }
        self.preview_ui_dirty = true;
    }
}

/// Removes CR/LF and all Unicode control characters from single-line clipboard paste input (root ADR 0198).
#[must_use]
pub(crate) fn sanitize_pasted_single_line_text(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).collect()
}

impl VoxidApp {
    fn asset_text_field_mut(&mut self, field: AssetTextField) -> &mut String {
        match field {
            AssetTextField::SearchQuery => &mut self.asset_filter.query,
            AssetTextField::ManualName => &mut self.manual_asset_name,
            AssetTextField::ManualPath => &mut self.manual_asset_path,
            AssetTextField::RecordingOutputDir => &mut self.recording_dir_input,
            AssetTextField::AssetLoadDir => &mut self.asset_dir_input,
            AssetTextField::ObsUrl => &mut self.obs_url_input,
            AssetTextField::ObsPasswordEnv => &mut self.obs_password_env_input,
            AssetTextField::ObsPassword => &mut self.obs_password_input,
            AssetTextField::ObsCrossfadeMs => &mut self.obs_crossfade_ms_input,
            AssetTextField::ObsFallbackSnapshot => &mut self.obs_fallback_snapshot_input,
            AssetTextField::ObsBindingScene => &mut self.obs_binding_scene_input,
            AssetTextField::ObsBindingSnapshot => &mut self.obs_binding_snapshot_input,
            AssetTextField::ObsBindingProfile => &mut self.obs_binding_profile_input,
        }
    }

    /// Focuses `field` and appends sanitized clipboard text without logging secrets (root ADR 0198).
    pub(crate) fn paste_clipboard_into_asset_field(
        &mut self,
        field: AssetTextField,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.active_asset_text_field = Some(field);
        self.asset_text_focus.focus(window, cx);
        let Some(raw) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return false;
        };
        let sanitized = sanitize_pasted_single_line_text(&raw);
        if sanitized.is_empty() {
            return false;
        }
        self.asset_text_field_mut(field).push_str(&sanitized);
        true
    }

    pub(crate) fn handle_asset_text_key_down(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = self.active_asset_text_field else {
            return;
        };
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        if key == "v" && !mods.alt && (mods.platform || mods.control) {
            let Some(raw) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                return;
            };
            let sanitized = sanitize_pasted_single_line_text(&raw);
            if !sanitized.is_empty() {
                self.asset_text_field_mut(field).push_str(&sanitized);
                cx.notify();
            }
            return;
        }
        let target = self.asset_text_field_mut(field);
        match key {
            "escape" => {
                self.active_asset_text_field = None;
                cx.notify();
            }
            "enter" => {
                if field == AssetTextField::ManualPath || field == AssetTextField::ManualName {
                    self.register_manual_asset_from_form();
                } else if field == AssetTextField::RecordingOutputDir {
                    self.save_recording_settings();
                } else if field == AssetTextField::AssetLoadDir {
                    let raw = self.asset_dir_input.clone();
                    if !raw.trim().is_empty() {
                        self.add_asset_load_dir(&raw);
                    }
                } else if matches!(
                    field,
                    AssetTextField::ObsUrl
                        | AssetTextField::ObsPasswordEnv
                        | AssetTextField::ObsPassword
                        | AssetTextField::ObsCrossfadeMs
                        | AssetTextField::ObsFallbackSnapshot
                ) {
                    let _ = self.save_obs_settings();
                } else if matches!(
                    field,
                    AssetTextField::ObsBindingScene
                        | AssetTextField::ObsBindingSnapshot
                        | AssetTextField::ObsBindingProfile
                ) {
                    let scene = self.obs_binding_scene_input.clone();
                    let snap = self.obs_binding_snapshot_input.clone();
                    let prof = self.obs_binding_profile_input.clone();
                    let _ = self.add_obs_scene_binding(
                        &scene,
                        (!snap.trim().is_empty()).then_some(snap.trim()),
                        (!prof.trim().is_empty()).then_some(prof.trim()),
                    );
                } else {
                    self.active_asset_text_field = None;
                }
                cx.notify();
            }
            "backspace" => {
                target.pop();
                cx.notify();
            }
            "space" => {
                target.push(' ');
                cx.notify();
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                    && let Some(ch) = event.keystroke.key_char.as_deref()
                    && !ch.chars().any(char::is_control)
                {
                    target.push_str(ch);
                    cx.notify();
                }
            }
        }
    }
}
