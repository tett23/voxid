//! WASM browser-trial bridge platform adapter and noop providers (ADR 0178).

use voxid::config::WindowBoundsConfig;
use voxid::driver::{
    GuiDriverInstallOutcome, GuiDriverInstaller, MicrophonePermission,
    MicrophonePermissionProvider, SystemAudioPermission, SystemAudioPermissionProvider,
    SystemSettingsOpener, SystemSettingsPane,
};
use voxid::engine::EngineError;

use super::{BridgeCore, BridgePlatformAdapter, PlatformProviders};
use crate::bridge::DaemonLogOpener;

/// Noop microphone permission provider for the browser trial.
#[derive(Debug, Default)]
pub struct WasmNoopMicProvider;

impl MicrophonePermissionProvider for WasmNoopMicProvider {
    fn authorization_status(&self) -> MicrophonePermission {
        MicrophonePermission::NotApplicable
    }

    fn request_access(&mut self) -> MicrophonePermission {
        MicrophonePermission::NotApplicable
    }
}

/// Noop system audio permission provider for the browser trial.
#[derive(Debug, Default)]
pub struct WasmNoopSysAudioProvider;

impl SystemAudioPermissionProvider for WasmNoopSysAudioProvider {
    fn authorization_status(&self) -> SystemAudioPermission {
        SystemAudioPermission::NotApplicable
    }

    fn request_access(&mut self) -> SystemAudioPermission {
        SystemAudioPermission::NotApplicable
    }
}

/// Noop driver installer for the browser trial.
#[derive(Debug, Default)]
pub struct WasmNoopDriverInstaller;

impl GuiDriverInstaller for WasmNoopDriverInstaller {
    fn install_driver(&mut self) -> GuiDriverInstallOutcome {
        GuiDriverInstallOutcome::Failed("unsupported in browser trial".to_string())
    }
}

/// Noop daemon log opener for the browser trial.
#[derive(Debug, Default)]
pub struct WasmNoopDaemonLogOpener;

impl DaemonLogOpener for WasmNoopDaemonLogOpener {
    fn open_logs(&mut self, _paths: &voxid::diagnostics::DaemonLogPaths) -> Result<(), String> {
        Err("unsupported in browser trial".to_string())
    }
}

/// Noop system settings opener for the browser trial.
#[derive(Debug, Default)]
pub struct WasmNoopSettingsOpener;

impl SystemSettingsOpener for WasmNoopSettingsOpener {
    fn open_pane(&mut self, _pane: SystemSettingsPane) -> Result<(), String> {
        Err("unsupported in browser trial".to_string())
    }
}

/// Platform adapter for the in-process browser trial (`wasm32`).
#[derive(Debug, Default)]
pub struct WasmBridgePlatformAdapter;

impl BridgePlatformAdapter for WasmBridgePlatformAdapter {
    fn shutdown(&mut self, core: &mut BridgeCore) -> Result<(), EngineError> {
        core.stop_runtime();
        Ok(())
    }

    fn set_window_bounds(&mut self, core: &mut BridgeCore, bounds: WindowBoundsConfig) {
        core.apply_window_bounds(bounds);
    }

    fn poll_background(&mut self, _core: &mut BridgeCore) -> bool {
        false
    }
}

/// Constructs default noop providers for the browser trial.
#[must_use]
pub fn default_providers() -> PlatformProviders {
    PlatformProviders {
        mic_provider: Box::new(WasmNoopMicProvider),
        sys_audio_provider: Box::new(WasmNoopSysAudioProvider),
        driver_installer: Box::new(WasmNoopDriverInstaller),
        settings_opener: Box::new(WasmNoopSettingsOpener),
        log_opener: Box::new(WasmNoopDaemonLogOpener),
        #[cfg(not(target_family = "wasm"))]
        windows_probe: None,
    }
}
