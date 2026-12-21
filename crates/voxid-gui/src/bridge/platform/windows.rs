//! Windows typed platform providers (ADR 0178, ADR 0191).

#[cfg(target_os = "windows")]
use super::PlatformProviders;
use voxid::driver::{
    MicrophonePermission, MicrophonePermissionProvider, SystemAudioPermission,
    SystemAudioPermissionProvider, SystemSettingsOpener, SystemSettingsPane,
};

/// Windows microphone permission provider.
///
/// Windows desktop apps do not use macOS TCC authorization prompts, so this
/// typed adapter reports [`MicrophonePermission::NotApplicable`].
#[derive(Debug, Default)]
pub struct WindowsMicrophonePermissionProvider;

impl MicrophonePermissionProvider for WindowsMicrophonePermissionProvider {
    fn authorization_status(&self) -> MicrophonePermission {
        MicrophonePermission::NotApplicable
    }

    fn request_access(&mut self) -> MicrophonePermission {
        MicrophonePermission::NotApplicable
    }
}

/// Windows system audio capture permission provider.
///
/// Windows WASAPI loopback does not use macOS TCC screen-capture authorization.
#[derive(Debug, Default)]
pub struct WindowsSystemAudioPermissionProvider;

impl SystemAudioPermissionProvider for WindowsSystemAudioPermissionProvider {
    fn authorization_status(&self) -> SystemAudioPermission {
        SystemAudioPermission::NotApplicable
    }

    fn request_access(&mut self) -> SystemAudioPermission {
        SystemAudioPermission::NotApplicable
    }
}

/// Windows system settings pane opener (terminal-free, ADR 0191).
///
/// Returns a Windows-specific error rather than spawning a shell process or
/// emitting a browser-trial placeholder message.
#[derive(Debug, Default)]
pub struct WindowsSystemSettingsOpener;

impl SystemSettingsOpener for WindowsSystemSettingsOpener {
    fn open_pane(&mut self, pane: SystemSettingsPane) -> Result<(), String> {
        let label = match pane {
            SystemSettingsPane::Microphone => "Microphone privacy",
            SystemSettingsPane::ScreenAndSystemAudio => "System audio privacy",
        };
        Err(format!(
            "automatic opening of Windows {label} settings is not supported"
        ))
    }
}

/// Constructs default Windows OS providers, preserving ADR 0191's
/// `WindowsDriverInstaller` and `Win32WindowsDriverProbe`.
#[cfg(target_os = "windows")]
#[must_use]
pub fn default_providers() -> PlatformProviders {
    use voxid::driver::inspect::{Win32WindowsDriverProbe, WindowsDriverInstaller};

    use crate::bridge::OsDaemonLogOpener;

    PlatformProviders {
        mic_provider: Box::new(WindowsMicrophonePermissionProvider),
        sys_audio_provider: Box::new(WindowsSystemAudioPermissionProvider),
        driver_installer: Box::new(WindowsDriverInstaller::from_env()),
        settings_opener: Box::new(WindowsSystemSettingsOpener),
        log_opener: Box::new(OsDaemonLogOpener),
        windows_probe: Some(Box::new(Win32WindowsDriverProbe)),
    }
}
