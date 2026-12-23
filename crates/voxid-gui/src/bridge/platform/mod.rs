//! Cross-platform bridge core state and adapter contracts (ADR 0178).

pub mod unix;
pub mod wasm;
pub mod windows;

use std::path::PathBuf;

use voxid::config::{VoxidConfig, WindowBoundsConfig};
#[cfg(not(target_family = "wasm"))]
use voxid::driver::WindowsDriverProbe;
use voxid::driver::{
    GuiDriverInstaller, MicrophonePermissionProvider, SystemAudioPermissionProvider,
    SystemSettingsOpener,
};
use voxid::engine::{AudioEngineRuntime, EngineError, RuntimeMode};

use crate::bridge::DaemonLogOpener;
use crate::tray::DaemonLifecycleState;

/// Common cross-platform state owned by a bridge instance (ADR 0178 `I7`).
///
/// Constructing this exclusively via [`BridgeCore::new`] guarantees that no
/// target-specific startup path can omit a required field such as `obs_warnings`.
pub struct BridgeCore {
    pub mode: RuntimeMode,
    pub daemon_lifecycle_state: DaemonLifecycleState,
    pub config_path: PathBuf,
    pub config: VoxidConfig,
    pub pending_save: bool,
    pub config_save_count: u64,
    pub last_written_toml: Option<String>,
    pub shut_down: bool,
    pub obs_warnings: Vec<String>,
    pub runtime: Option<AudioEngineRuntime>,
}

impl BridgeCore {
    /// Initializes all platform-independent bridge fields in one constructor (ADR 0178 `I7`).
    #[must_use]
    pub fn new(
        mode: RuntimeMode,
        daemon_lifecycle_state: DaemonLifecycleState,
        config_path: PathBuf,
        config: VoxidConfig,
        runtime: Option<AudioEngineRuntime>,
    ) -> Self {
        Self {
            mode,
            daemon_lifecycle_state,
            config_path,
            config,
            pending_save: false,
            config_save_count: 0,
            last_written_toml: None,
            shut_down: false,
            obs_warnings: Vec::new(),
            runtime,
        }
    }

    /// Attaches initial OBS warnings collected during startup.
    #[must_use]
    pub fn with_obs_warnings(mut self, obs_warnings: Vec<String>) -> Self {
        self.obs_warnings = obs_warnings;
        self
    }

    /// Stops and drops the in-process runtime, if present.
    pub fn stop_runtime(&mut self) {
        if let Some(rt) = &mut self.runtime {
            rt.stop();
        }
        let _ = self.runtime.take();
    }

    /// Synchronizes `self.config` into the in-process runtime, if present.
    pub fn sync_runtime_config(&mut self) {
        if let Some(rt) = &mut self.runtime {
            rt.sync_config(self.config.clone());
        }
    }

    /// Flushes `self.config` to `self.config_path` when `pending_save` is set on native targets.
    ///
    /// On `wasm32`, this is a no-op because no local filesystem is available.
    pub fn flush_pending_save_to_disk(&mut self) -> Result<(), EngineError> {
        #[cfg(not(target_family = "wasm"))]
        {
            if self.pending_save {
                let plan = crate::bridge::plan_save(
                    &self.config_path,
                    &self.config,
                    self.last_written_toml.as_deref(),
                )?;
                let lock = voxid::fs::ConfigLock::acquire_or_unlocked(
                    &self.config_path,
                    crate::bridge::SHUTDOWN_LOCK_WAIT,
                )
                .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;
                crate::bridge::write_save_plan(
                    &lock,
                    plan,
                    &mut self.last_written_toml,
                    &mut self.config_save_count,
                )?;
                self.pending_save = false;
            }
        }
        Ok(())
    }

    /// Updates `config.window_bounds` in memory and marks `pending_save` when changed.
    pub fn apply_window_bounds(&mut self, bounds: WindowBoundsConfig) -> bool {
        if self.config.window_bounds.as_ref() == Some(&bounds) {
            return false;
        }
        self.config.window_bounds = Some(bounds);
        self.sync_runtime_config();
        self.pending_save = true;
        true
    }

    /// Runs idempotent shutdown through `adapter` and transitions lifecycle state to `Stopped`.
    pub fn shutdown_with<A: BridgePlatformAdapter>(
        &mut self,
        adapter: &mut A,
    ) -> Result<(), EngineError> {
        if self.shut_down {
            return Ok(());
        }
        adapter.shutdown(self)?;
        self.shut_down = true;
        self.daemon_lifecycle_state = DaemonLifecycleState::Stopped;
        Ok(())
    }

    /// Delegates window bounds persistence to `adapter`.
    pub fn set_window_bounds_with<A: BridgePlatformAdapter>(
        &mut self,
        adapter: &mut A,
        bounds: WindowBoundsConfig,
    ) {
        adapter.set_window_bounds(self, bounds);
    }

    /// Delegates background polling to `adapter`.
    pub fn poll_background_with<A: BridgePlatformAdapter>(&mut self, adapter: &mut A) -> bool {
        adapter.poll_background(self)
    }

    pub(crate) fn flush_with_hook<F>(&mut self, hook: Option<F>) -> Result<(), EngineError>
    where
        F: FnOnce(&mut Self) -> Result<(), EngineError>,
    {
        match hook {
            Some(flush) => flush(self),
            None => self.flush_pending_save_to_disk(),
        }
    }
}

/// Platform-specific shutdown, window bounds, and background polling hooks (ADR 0178).
pub trait BridgePlatformAdapter {
    fn shutdown(&mut self, core: &mut BridgeCore) -> Result<(), EngineError>;
    fn set_window_bounds(&mut self, core: &mut BridgeCore, bounds: WindowBoundsConfig);
    fn poll_background(&mut self, core: &mut BridgeCore) -> bool;
}

type LifecycleHook<'a> = Box<dyn FnOnce(&mut BridgeCore) + 'a>;
type FlushHook<'a> = Box<dyn FnOnce(&mut BridgeCore) -> Result<(), EngineError> + 'a>;
type DirtyHook<'a> = Box<dyn FnMut(&mut BridgeCore) + 'a>;
type PollHook<'a> = Box<dyn FnMut(&mut BridgeCore) -> bool + 'a>;

/// Platform adapter implementing the bridge lifecycle on every native OS,
/// where the GUI is always an `AttachedClient` (ADR 0178, root ADR 0226).
#[derive(Default)]
pub struct NativeBridgePlatformAdapter<'a> {
    on_detach_attached: Option<LifecycleHook<'a>>,
    on_flush: Option<FlushHook<'a>>,
    on_dirty: Option<DirtyHook<'a>>,
    on_poll: Option<PollHook<'a>>,
}

impl<'a> NativeBridgePlatformAdapter<'a> {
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

impl BridgePlatformAdapter for NativeBridgePlatformAdapter<'_> {
    fn shutdown(&mut self, core: &mut BridgeCore) -> Result<(), EngineError> {
        match core.mode {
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

/// Default OS providers of the native target the GUI runs on.
#[cfg(not(target_family = "wasm"))]
#[must_use]
pub fn default_providers() -> PlatformProviders {
    #[cfg(unix)]
    {
        unix::default_providers()
    }
    #[cfg(windows)]
    {
        windows::default_providers()
    }
}

/// Typed bundle of OS integration providers injected into [`crate::bridge::GuiEngineBridge`].
pub struct PlatformProviders {
    pub mic_provider: Box<dyn MicrophonePermissionProvider>,
    pub sys_audio_provider: Box<dyn SystemAudioPermissionProvider>,
    pub driver_installer: Box<dyn GuiDriverInstaller>,
    pub settings_opener: Box<dyn SystemSettingsOpener>,
    pub log_opener: Box<dyn DaemonLogOpener>,
    #[cfg(not(target_family = "wasm"))]
    pub windows_probe: Option<Box<dyn WindowsDriverProbe>>,
}

/// Returns `true` if `mode` connects to an external resident daemon whose lifetime
/// and OS output mute state must survive GUI shutdown (ADR 0162, ADR 0175, ADR 0178 `I7`).
#[must_use]
pub const fn preserves_daemon_and_os_mute_on_shutdown(mode: RuntimeMode) -> bool {
    matches!(mode, RuntimeMode::AttachedClient)
}
