//! Unix / macOS / Linux bridge platform adapter (ADR 0178).

use voxid::config::WindowBoundsConfig;
use voxid::engine::{EngineError, RuntimeMode};

#[cfg(all(unix, not(target_family = "wasm")))]
use super::PlatformProviders;
use super::{BridgeCore, BridgePlatformAdapter};

type LifecycleHook<'a> = Box<dyn FnOnce(&mut BridgeCore) + 'a>;
type FlushHook<'a> = Box<dyn FnOnce(&mut BridgeCore) -> Result<(), EngineError> + 'a>;
type DirtyHook<'a> = Box<dyn FnMut(&mut BridgeCore) + 'a>;
type PollHook<'a> = Box<dyn FnMut(&mut BridgeCore) -> bool + 'a>;

/// Platform adapter implementing Unix / macOS / Linux bridge lifecycle semantics.
#[derive(Default)]
pub struct UnixBridgePlatformAdapter<'a> {
    on_stop_embedded_io: Option<LifecycleHook<'a>>,
    on_release_embedded_ipc: Option<LifecycleHook<'a>>,
    on_detach_attached: Option<LifecycleHook<'a>>,
    on_flush: Option<FlushHook<'a>>,
    on_dirty: Option<DirtyHook<'a>>,
    on_poll: Option<PollHook<'a>>,
}

impl<'a> UnixBridgePlatformAdapter<'a> {
    #[must_use]
    pub fn with_embedded_hooks(
        mut self,
        on_stop_embedded_io: impl FnOnce(&mut BridgeCore) + 'a,
        on_release_embedded_ipc: impl FnOnce(&mut BridgeCore) + 'a,
    ) -> Self {
        self.on_stop_embedded_io = Some(Box::new(on_stop_embedded_io));
        self.on_release_embedded_ipc = Some(Box::new(on_release_embedded_ipc));
        self
    }

    #[must_use]
    pub fn with_detach_hook(
        mut self,
        on_detach_attached: impl FnOnce(&mut BridgeCore) + 'a,
    ) -> Self {
        self.on_detach_attached = Some(Box::new(on_detach_attached));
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

impl BridgePlatformAdapter for UnixBridgePlatformAdapter<'_> {
    fn shutdown(&mut self, core: &mut BridgeCore) -> Result<(), EngineError> {
        match core.mode {
            RuntimeMode::EmbeddedInGui => {
                if let Some(stop_io) = self.on_stop_embedded_io.take() {
                    stop_io(core);
                }
                core.stop_runtime();
                if let Some(release_ipc) = self.on_release_embedded_ipc.take() {
                    release_ipc(core);
                }
                core.flush_with_hook(self.on_flush.take())?;
            }
            RuntimeMode::AttachedClient => {
                if let Some(detach) = self.on_detach_attached.take() {
                    detach(core);
                }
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

/// Constructs default Unix / macOS / Linux OS providers.
#[cfg(all(unix, not(target_family = "wasm")))]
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
