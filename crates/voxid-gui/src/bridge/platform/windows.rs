//! Windows bridge platform adapter and typed platform providers (ADR 0178, ADR 0191).

use voxid::config::WindowBoundsConfig;
use voxid::driver::{
    MicrophonePermission, MicrophonePermissionProvider, SystemAudioPermission,
    SystemAudioPermissionProvider, SystemSettingsOpener, SystemSettingsPane,
};
use voxid::engine::{EngineError, RuntimeMode};

#[cfg(target_os = "windows")]
use super::PlatformProviders;
use super::{BridgeCore, BridgePlatformAdapter};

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

type LifecycleHook<'a> = Box<dyn FnOnce(&mut BridgeCore) + 'a>;
type FlushHook<'a> = Box<dyn FnOnce(&mut BridgeCore) -> Result<(), EngineError> + 'a>;
type DirtyHook<'a> = Box<dyn FnMut(&mut BridgeCore) + 'a>;
type PollHook<'a> = Box<dyn FnMut(&mut BridgeCore) -> bool + 'a>;

/// Platform adapter implementing Windows bridge lifecycle semantics (ADR 0178 `I7`).
#[derive(Default)]
pub struct WindowsBridgePlatformAdapter<'a> {
    on_stop_embedded_io: Option<LifecycleHook<'a>>,
    on_release_embedded_resources: Option<LifecycleHook<'a>>,
    on_flush: Option<FlushHook<'a>>,
    on_dirty: Option<DirtyHook<'a>>,
    on_poll: Option<PollHook<'a>>,
}

impl<'a> WindowsBridgePlatformAdapter<'a> {
    #[must_use]
    pub fn with_embedded_hooks(
        mut self,
        on_stop_embedded_io: impl FnOnce(&mut BridgeCore) + 'a,
        on_release_embedded_resources: impl FnOnce(&mut BridgeCore) + 'a,
    ) -> Self {
        self.on_stop_embedded_io = Some(Box::new(on_stop_embedded_io));
        self.on_release_embedded_resources = Some(Box::new(on_release_embedded_resources));
        self
    }

    #[must_use]
    pub fn with_flush_hook(
        mut self,
        on_flush: impl FnOnce(&mut BridgeCore) -> Result<(), EngineError> + 'a,
    ) -> Self {
        self.on_flush = Some(Box::new(on_flush));
        self
    }

    #[must_use]
    pub fn with_dirty_hook(mut self, on_dirty: impl FnMut(&mut BridgeCore) + 'a) -> Self {
        self.on_dirty = Some(Box::new(on_dirty));
        self
    }

    #[must_use]
    pub fn with_poll_hook(mut self, on_poll: impl FnMut(&mut BridgeCore) -> bool + 'a) -> Self {
        self.on_poll = Some(Box::new(on_poll));
        self
    }
}

impl BridgePlatformAdapter for WindowsBridgePlatformAdapter<'_> {
    fn shutdown(&mut self, core: &mut BridgeCore) -> Result<(), EngineError> {
        match core.mode {
            RuntimeMode::EmbeddedInGui => {
                if let Some(stop_io) = self.on_stop_embedded_io.take() {
                    stop_io(core);
                }
                core.stop_runtime();
                if let Some(release) = self.on_release_embedded_resources.take() {
                    release(core);
                }
                core.flush_with_hook(self.on_flush.take())?;
            }
            RuntimeMode::AttachedClient => {
                // Keep the resident daemon and OS mute state untouched (ADR 0162, ADR 0175, ADR 0178 I7).
                core.flush_with_hook(self.on_flush.take())?;
            }
            RuntimeMode::WasmInProcess => {
                core.stop_runtime();
            }
            RuntimeMode::HeadlessDaemon => {}
        }
        Ok(())
    }

    fn set_window_bounds(&mut self, core: &mut BridgeCore, bounds: WindowBoundsConfig) {
        if core.apply_window_bounds(bounds)
            && let Some(on_dirty) = self.on_dirty.as_mut()
        {
            on_dirty(core);
        }
    }

    fn poll_background(&mut self, core: &mut BridgeCore) -> bool {
        self.on_poll.as_mut().is_some_and(|poll| poll(core))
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
