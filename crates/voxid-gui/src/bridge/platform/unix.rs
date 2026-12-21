//! Unix / macOS / Linux bridge platform providers (ADR 0178).
//!
//! The lifecycle adapter is shared by every native OS
//! ([`super::NativeBridgePlatformAdapter`], root ADR 0226).

#[cfg(not(target_family = "wasm"))]
use super::PlatformProviders;

/// Constructs default Unix / macOS / Linux OS providers.
#[cfg(not(target_family = "wasm"))]
#[must_use]
pub fn default_providers() -> PlatformProviders {
    use voxid::driver::inspect::{
        MacOsSystemSettingsOpener, OsascriptDriverInstaller, SystemAudioPermissionDetector,
        SystemMicrophonePermissionProvider,
    };

    use crate::bridge::OsDaemonLogOpener;

    PlatformProviders {
        mic_provider: Box::new(SystemMicrophonePermissionProvider),
        sys_audio_provider: Box::new(SystemAudioPermissionDetector),
        driver_installer: Box::new(OsascriptDriverInstaller),
        settings_opener: Box::new(MacOsSystemSettingsOpener),
        log_opener: Box::new(OsDaemonLogOpener),
        windows_probe: None,
    }
}
