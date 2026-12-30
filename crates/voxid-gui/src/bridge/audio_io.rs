//! `audio_io` submodule of `GuiEngineBridge` (root ADR 0178).

#[cfg(not(target_family = "wasm"))]
use super::daemon_poll::PollKind;
use super::*;
use voxid::config::MonitorDeviceMemo;

/// Unified control, persistence, and metering bridge for `voxid-gui`.
/// Outcome of an asynchronous hardware buffer size switch on a background worker thread (ADR 0087).
#[cfg(not(target_family = "wasm"))]
pub enum BufferSwitchOutcome {
    /// Restarting with the requested `buffer_frames` succeeded.
    Switched {
        buffer_frames: u32,
        driver: voxid::io::PlatformAudioIoDriver,
    },
    /// Starting with the new `buffer_frames` failed; rolled back to `restored_frames` or `TimerFallback`.
    RolledBack {
        restored_frames: u32,
        driver: Option<voxid::io::PlatformAudioIoDriver>,
        error: String,
    },
}

/// Handle for collecting an in-flight asynchronous buffer size switch (ADR 0087).
#[cfg(not(target_family = "wasm"))]
pub struct PendingBufferSwitch {
    pub target_frames: u32,
    pub rx: std::sync::mpsc::Receiver<BufferSwitchOutcome>,
    pub join_handle: Option<std::thread::JoinHandle<()>>,
}

/// Non-blocking poll result from [`GuiEngineBridge::poll_buffer_frames_switch`] (ADR 0087).
pub enum BufferSwitchPoll {
    /// Background worker is still running.
    Pending,
    /// Switch succeeded and `config.toml` was immediately saved.
    Completed(AudioEngineStatus),
    /// Switch failed and driver was recovered to previous config or `TimerFallback`.
    FailedRecovered {
        status: AudioEngineStatus,
        error: String,
    },
    /// Worker thread disconnected without sending an outcome.
    Disconnected(String),
}

#[cfg(not(target_family = "wasm"))]
pub(super) use voxid::io::coreaudio_restart_generation as current_coreaudio_restart_generation;

#[cfg(not(target_family = "wasm"))]
pub(super) struct MonitorSwitchOutcome {
    driver: voxid::io::PlatformAudioIoDriver,
    restored_graph: Option<voxid::engine::AudioGraph>,
    warnings: Vec<String>,
}

#[cfg(not(target_family = "wasm"))]
pub(super) fn start_driver_with_fallback(
    driver: &mut voxid::io::PlatformAudioIoDriver,
    graph: voxid::engine::AudioGraph,
    config: &VoxidConfig,
    context_label: &str,
    warnings: &mut Vec<String>,
) -> Option<voxid::engine::AudioGraph> {
    let outcome = driver.start_with_config_and_fallback(graph, config, context_label);
    warnings.extend(outcome.warnings);
    outcome.unrecovered_graph
}

#[cfg(not(target_family = "wasm"))]
const fn is_deck_file(kind: voxid::engine::FaultedSourceKind) -> bool {
    use voxid::engine::FaultedSourceKind::{BgmTrack, FoleyTrack, SeButton};
    matches!(kind, BgmTrack | FoleyTrack | SeButton)
}

impl GuiEngineBridge {
    /// Replaces the preflight and driver-action providers (primarily for automated tests).
    pub fn set_preflight_environment(
        &mut self,
        platform: Platform,
        hal_dir: PathBuf,
        mic_provider: Box<dyn MicrophonePermissionProvider>,
        sys_audio_provider: Box<dyn SystemAudioPermissionProvider>,
        driver_installer: Box<dyn GuiDriverInstaller>,
        settings_opener: Box<dyn SystemSettingsOpener>,
    ) {
        self.platform = platform;
        self.hal_dir = hal_dir;
        self.mic_provider = mic_provider;
        self.sys_audio_provider = sys_audio_provider;
        self.driver_installer = driver_installer;
        self.settings_opener = settings_opener;
    }

    /// Injects or clears the Windows driver installation probe (ADR 0191).
    #[cfg(not(target_family = "wasm"))]
    pub fn set_windows_driver_probe(&mut self, probe: Option<Box<dyn WindowsDriverProbe>>) {
        self.windows_probe = probe;
    }

    /// Returns the configured target [`Platform`] for this bridge (ADR 0189).
    #[must_use]
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// Returns the full read-only [`DriverStatus`] snapshot for this bridge (ADR 0189, ADR 0191).
    #[must_use]
    pub fn driver_status(&self) -> DriverStatus {
        #[cfg(not(target_family = "wasm"))]
        {
            let pipewire = if self.platform == Platform::Linux {
                voxid::driver::inspect::inspect_pipewire_status()
            } else {
                None
            };
            collect_status_with_windows_bridge(
                self.platform,
                &self.hal_dir,
                self.mic_provider.as_ref(),
                self.sys_audio_provider.as_ref(),
                pipewire,
                self.windows_probe.as_deref(),
            )
        }
        #[cfg(target_family = "wasm")]
        {
            DriverStatus {
                platform: self.platform,
                install: DriverInstallState::NotApplicable,
                engine_version: voxid::VERSION.to_string(),
                engine_protocol_version: SHM_PROTOCOL_VERSION,
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                pipewire: None,
            }
        }
    }

    /// Evaluates current driver installation and OS TCC permission state without prompting.
    #[must_use]
    pub fn refresh_preflight(&self) -> PreflightReport {
        #[cfg(not(target_family = "wasm"))]
        {
            let status = self.driver_status();
            evaluate_preflight(&status, &self.config)
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = evaluate_preflight;
            PreflightReport {
                compatibility: Compatibility::NotApplicable,
                microphone: MicrophonePermission::NotApplicable,
                system_audio: SystemAudioPermission::NotApplicable,
                warnings: Vec::new(),
                virtual_routing_ready: true,
            }
        }
    }

    /// Triggers privileged `Voxid.driver` installation or update via the configured installer.
    pub fn install_or_update_driver(&mut self) -> GuiDriverInstallOutcome {
        self.driver_installer.install_driver()
    }

    /// Spawns privileged `Voxid.driver` installation or update in a background thread when supported.
    #[cfg(not(target_family = "wasm"))]
    pub fn spawn_install_or_update_driver(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<GuiDriverInstallOutcome>> {
        self.driver_installer.spawn_install()
    }

    /// Triggers privileged driver uninstallation via the configured installer (ADR 0189).
    pub fn uninstall_driver(&mut self) -> GuiDriverUninstallOutcome {
        self.driver_installer.uninstall_driver()
    }

    /// Spawns privileged driver uninstallation in a background thread when supported (ADR 0189).
    #[cfg(not(target_family = "wasm"))]
    pub fn spawn_uninstall_driver(
        &mut self,
    ) -> Option<std::sync::mpsc::Receiver<GuiDriverUninstallOutcome>> {
        self.driver_installer.spawn_uninstall()
    }

    /// Requests macOS microphone permission when `NotDetermined`.
    pub fn request_microphone_access(&mut self) -> MicrophonePermission {
        self.mic_provider.request_access()
    }

    /// Requests macOS system audio recording permission.
    pub fn request_system_audio_access(&mut self) -> SystemAudioPermission {
        self.sys_audio_provider.request_access()
    }

    /// Opens macOS System Settings to Privacy & Security -> Microphone.
    pub fn open_microphone_settings(&mut self) -> Result<(), String> {
        self.settings_opener
            .open_pane(SystemSettingsPane::Microphone)
    }

    /// Opens macOS System Settings to Privacy & Security -> Screen & System Audio Recording.
    pub fn open_system_audio_settings(&mut self) -> Result<(), String> {
        self.settings_opener
            .open_pane(SystemSettingsPane::ScreenAndSystemAudio)
    }

    /// Returns the configured block size of the active `PlatformAudioIoDriver`, if any.
    #[cfg(not(target_family = "wasm"))]
    #[must_use]
    pub fn io_block_frames(&self) -> Option<usize> {
        self.io_driver.as_ref().map(|d| d.block_frames())
    }

    /// Safely updates `audio.buffer_frames` outside the real-time audio thread by stopping
    /// the active I/O driver, resizing the recovered `AudioGraph`, persisting the config,
    /// and restarting the driver with the new hardware buffer size (ADR 0023).
    pub fn set_buffer_frames(
        &mut self,
        buffer_frames: u32,
    ) -> Result<AudioEngineStatus, EngineError> {
        let mut next = self.config.clone();
        next.audio.buffer_frames = buffer_frames;
        next.validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        if self.config.audio.buffer_frames == buffer_frames {
            return Ok(self.status());
        }

        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            self.commit_daemon(next)?;
            return Ok(self.status());
        }

        self.config.audio.buffer_frames = buffer_frames;
        if let Some(rt) = &mut self.runtime {
            rt.update_buffer_frames(buffer_frames)?;
        }

        let _ = self.save_config_now();
        Ok(self.status())
    }

    /// Returns `true` while an asynchronous buffer size switch is in progress (ADR 0087).
    #[must_use]
    pub fn has_pending_buffer_switch(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.pending_buffer_switch.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Applies a buffer size switch synchronously through the attached daemon or the
    /// `wasm32` runtime and returns `Ok(false)` (ADR 0087, root ADR 0226).
    pub fn begin_buffer_frames_switch(&mut self, buffer_frames: u32) -> Result<bool, EngineError> {
        let mut next_config = self.config.clone();
        next_config.audio.buffer_frames = buffer_frames;
        next_config
            .validate()
            .map_err(|e| EngineError::InvalidConfig(e.to_string()))?;

        if self.has_pending_buffer_switch() {
            return Err(EngineError::AlreadyRunning);
        }
        if self.config.audio.buffer_frames == buffer_frames {
            return Ok(false);
        }

        self.set_buffer_frames(buffer_frames)?;
        Ok(false)
    }

    /// Non-blockingly polls an in-flight asynchronous buffer size switch, updating bridge
    /// state and persisting `config.toml` immediately on success (ADR 0087, ADR 0072).
    pub fn poll_buffer_frames_switch(&mut self) -> Option<BufferSwitchPoll> {
        #[cfg(not(target_family = "wasm"))]
        {
            let poll_res = {
                let pending = self.pending_buffer_switch.as_ref()?;
                pending.rx.try_recv()
            };
            match poll_res {
                Err(std::sync::mpsc::TryRecvError::Empty) => Some(BufferSwitchPoll::Pending),
                Ok(outcome) => {
                    if let Some(mut pending) = self.pending_buffer_switch.take()
                        && let Some(handle) = pending.join_handle.take()
                    {
                        let _ = handle.join();
                    }
                    match outcome {
                        BufferSwitchOutcome::Switched {
                            buffer_frames,
                            mut driver,
                        } => {
                            self.backend_warnings.extend(driver.take_warnings());
                            let callbacks =
                                voxid::io::AudioIoDriver::stats(&driver).callbacks_processed;
                            self.io_stall_monitor.reset(
                                current_coreaudio_restart_generation(),
                                callbacks,
                                Instant::now(),
                            );
                            self.io_driver = Some(driver);
                            self.config.audio.buffer_frames = buffer_frames;
                            if let Some(rt) = &mut self.runtime {
                                let _ = rt.update_buffer_frames(buffer_frames);
                            }
                            let _ = self.save_config_now();
                            Some(BufferSwitchPoll::Completed(self.status()))
                        }
                        BufferSwitchOutcome::RolledBack {
                            restored_frames,
                            driver,
                            error,
                        } => {
                            if let Some(mut d) = driver {
                                self.backend_warnings.extend(d.take_warnings());
                                let callbacks =
                                    voxid::io::AudioIoDriver::stats(&d).callbacks_processed;
                                self.io_stall_monitor.reset(
                                    current_coreaudio_restart_generation(),
                                    callbacks,
                                    Instant::now(),
                                );
                                self.io_driver = Some(d);
                            }
                            self.config.audio.buffer_frames = restored_frames;
                            if let Some(rt) = &mut self.runtime {
                                let _ = rt.update_buffer_frames(restored_frames);
                            }
                            Some(BufferSwitchPoll::FailedRecovered {
                                status: self.status(),
                                error,
                            })
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if let Some(mut pending) = self.pending_buffer_switch.take()
                        && let Some(handle) = pending.join_handle.take()
                    {
                        let _ = handle.join();
                    }
                    Some(BufferSwitchPoll::Disconnected(
                        "Buffer size switch worker disconnected unexpectedly.".to_string(),
                    ))
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            None
        }
    }

    /// Injects a test receiver for an in-flight asynchronous buffer size switch (ADR 0087).
    #[cfg(not(target_family = "wasm"))]
    pub fn inject_buffer_switch_rx_for_test(
        &mut self,
        target_frames: u32,
        rx: std::sync::mpsc::Receiver<BufferSwitchOutcome>,
    ) {
        self.pending_buffer_switch = Some(PendingBufferSwitch {
            target_frames,
            rx,
            join_handle: None,
        });
    }

    /// Drains all available [`WaveformBucket`]s from the active engine, attached ring,
    /// `TelemetryShmRing`, or `IpcRequest::PollTelemetry` fallback (ADR 0162).
    pub fn drain_waveform_buckets(&mut self, mut f: impl FnMut(WaveformBucket)) {
        if let Some(rt) = &mut self.runtime {
            rt.drain_waveform_buckets(&mut f);
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(rx) = &mut self.attached_wf_rx {
                rx.drain_into(&mut f);
            }
            if let Some(reader) = &mut self.telemetry_reader {
                reader.drain_into(&mut f);
                self.attached_telemetry_epoch = reader.last_epoch();
                self.attached_telemetry_seq = reader.last_seq();
            } else if self.mode == RuntimeMode::AttachedClient
                && self.attached_telemetry_poll_enabled
            {
                if let Some(Ok(IpcResponse::TelemetryBatch {
                    epoch,
                    latest_seq,
                    buckets,
                })) = self.poll.take(PollKind::Telemetry)
                {
                    self.attached_telemetry_epoch = epoch;
                    self.attached_telemetry_seq = latest_seq;
                    for b in buckets {
                        f(b);
                    }
                }
                if self
                    .last_telemetry_poll_at
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(25))
                {
                    self.last_telemetry_poll_at = Some(Instant::now());
                    let request = IpcRequest::PollTelemetry {
                        epoch: self.attached_telemetry_epoch,
                        since_seq: self.attached_telemetry_seq,
                        max_buckets: 512,
                    };
                    self.ask_daemon(PollKind::Telemetry, request);
                }
            }
        }
    }

    /// Returns whether an asynchronous monitor-device driver restart is in progress.
    #[must_use]
    pub fn is_monitor_device_switch_in_progress(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.monitor_switch_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Polls a background monitor-device driver restart and restores `io_driver` on completion.
    pub fn poll_monitor_device_switch(&mut self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            let Some(rx) = &self.monitor_switch_rx else {
                return false;
            };
            match rx.try_recv() {
                Ok(outcome) => {
                    self.monitor_switch_rx = None;
                    self.backend_warnings.extend(outcome.warnings);
                    if let Some(graph) = outcome.restored_graph
                        && let Some(rt) = &mut self.runtime
                    {
                        rt.restore_graph(graph);
                    }
                    if self.monitor_switch_pending_restart && self.runtime.is_some() {
                        self.monitor_switch_pending_restart = false;
                        self.spawn_monitor_driver_restart(outcome.driver);
                    } else {
                        self.monitor_switch_pending_restart = false;
                        let callbacks =
                            voxid::io::AudioIoDriver::stats(&outcome.driver).callbacks_processed;
                        self.io_stall_monitor.reset(
                            current_coreaudio_restart_generation(),
                            callbacks,
                            Instant::now(),
                        );
                        self.io_driver = Some(outcome.driver);
                    }
                    true
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.monitor_switch_rx = None;
                    self.monitor_switch_pending_restart = false;
                    true
                }
            }
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn poll_io_stall_recovery(&mut self) {
        if self.runtime.is_none()
            || self.monitor_switch_rx.is_some()
            || self.pending_buffer_switch.is_some()
        {
            return;
        }
        let Some(driver) = self.io_driver.as_ref() else {
            return;
        };
        let stats = voxid::io::AudioIoDriver::stats(driver);
        let generation = current_coreaudio_restart_generation();
        let now = Instant::now();
        if self.io_stall_monitor.evaluate(
            stats.clock_mode,
            stats.callbacks_processed,
            generation,
            now,
            false,
        ) || driver.output_timing_changed(now)
        {
            self.restart_io_driver_async();
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn current_virtual_device_ids(
        &self,
    ) -> std::collections::BTreeMap<
        (voxid::backend::DeviceDirection, String),
        voxid::backend::DeviceId,
    > {
        self.runtime
            .as_ref()
            .map(|rt| rt.virtual_backend_device_ids().clone())
            .unwrap_or_default()
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn spawn_monitor_driver_restart(
        &mut self,
        mut driver: voxid::io::PlatformAudioIoDriver,
    ) {
        #[cfg(target_os = "linux")]
        driver.set_virtual_device_ids(self.current_virtual_device_ids());
        let config_snapshot = self.config.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.monitor_switch_rx = Some(rx);
        std::thread::spawn(move || {
            let mut warnings = Vec::new();
            let mut restored_graph = None;
            if let Ok(Some(graph)) = voxid::io::AudioIoDriver::stop(&mut driver) {
                #[cfg(target_os = "macos")]
                let device_ready = voxid::io_macos::wait_for_default_output_device().is_some();
                #[cfg(not(target_os = "macos"))]
                let device_ready = true;

                if device_ready {
                    restored_graph = start_driver_with_fallback(
                        &mut driver,
                        graph,
                        &config_snapshot,
                        "monitor device switch driver restart",
                        &mut warnings,
                    );
                } else {
                    warnings.push(
                        "coreaudiod restart wait timed out; falling back to timer mode".to_string(),
                    );
                    if let Err((unrecovered, fb_err)) =
                        driver.start_timer_fallback(graph, &config_snapshot)
                    {
                        warnings.push(format!(
                            "coreaudiod restart timer fallback failed ({fb_err})"
                        ));
                        restored_graph = Some(unrecovered);
                    }
                    warnings.extend(driver.take_warnings());
                }
            }
            let _ = tx.send(MonitorSwitchOutcome {
                driver,
                restored_graph,
                warnings,
            });
        });
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn wait_for_monitor_device_switch(&mut self) {
        if let Some(rx) = self.monitor_switch_rx.take() {
            self.monitor_switch_pending_restart = false;
            if let Ok(outcome) = rx.recv() {
                self.backend_warnings.extend(outcome.warnings);
                if let Some(graph) = outcome.restored_graph
                    && let Some(rt) = &mut self.runtime
                {
                    rt.restore_graph(graph);
                }
                let callbacks =
                    voxid::io::AudioIoDriver::stats(&outcome.driver).callbacks_processed;
                self.io_stall_monitor.reset(
                    current_coreaudio_restart_generation(),
                    callbacks,
                    Instant::now(),
                );
                self.io_driver = Some(outcome.driver);
            }
        }
    }

    pub fn set_monitor_device(&mut self, device: Option<String>) -> Result<(), EngineError> {
        self.set_monitor_device_with_memo(device, None)
    }

    /// Same as [`Self::set_monitor_device`], and saves `memo` with it when there is one
    /// (root ADR 0254).
    pub(crate) fn set_monitor_device_with_memo(
        &mut self,
        device: Option<String>,
        memo: Option<MonitorDeviceMemo>,
    ) -> Result<(), EngineError> {
        // The daemon restarts its I/O driver only on a committed config change, so the
        // attached GUI commits the new monitor device; the full commit reads the driver
        // warnings back (ADR 0111, root ADR 0226).
        #[cfg(not(target_family = "wasm"))]
        if self.runtime.is_none() && self.mode == RuntimeMode::AttachedClient {
            let mut next = self.config.clone();
            next.monitor_device = device;
            next.last_monitor_device = memo.or(next.last_monitor_device);
            self.commit_daemon(next)?;
            return Ok(());
        }
        self.config.monitor_device = device.clone();
        if memo.is_some() {
            self.config.last_monitor_device = memo;
        }
        self.mark_dirty();
        let res = self.dispatch_command(EngineCommand::SetMonitorDevice(device));
        #[cfg(not(target_family = "wasm"))]
        if self.runtime.is_some() {
            if let Some(driver) = self.io_driver.take() {
                self.spawn_monitor_driver_restart(driver);
            } else if self.monitor_switch_rx.is_some() {
                self.monitor_switch_pending_restart = true;
            }
        }
        res
    }

    /// ドライバ導入または更新後に、メインスレッドをブロックせず `io_driver` を再起動する。
    pub fn restart_io_driver_async(&mut self) {
        #[cfg(not(target_family = "wasm"))]
        if self.runtime.is_some() {
            if let Some(driver) = self.io_driver.take() {
                self.spawn_monitor_driver_restart(driver);
            } else if self.monitor_switch_rx.is_some() {
                self.monitor_switch_pending_restart = true;
            }
        } else if self.mode == RuntimeMode::AttachedClient {
            let _ = self.send_attached_request(&IpcRequest::ReloadConfig);
            let _ = self.refresh_io_diagnostics();
        }
    }

    /// Returns `true` when an in-process `io_driver` is currently held by the bridge.
    #[must_use]
    pub const fn has_io_driver(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.io_driver.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Returns the active `IoClockMode` of the in-process `io_driver`, if held.
    #[must_use]
    pub fn io_clock_mode(&self) -> Option<voxid::io::IoClockMode> {
        #[cfg(not(target_family = "wasm"))]
        {
            self.io_driver
                .as_ref()
                .map(|d| voxid::io::AudioIoDriver::stats(d).clock_mode)
        }
        #[cfg(target_family = "wasm")]
        {
            None
        }
    }

    /// Test helper to backdate the I/O stall monitor progress timestamp (ADR 0124).
    #[doc(hidden)]
    pub fn backdate_io_stall_for_test(&mut self, elapsed: std::time::Duration) {
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(driver) = self.io_driver.as_ref() {
                self.io_stall_monitor.last_callbacks_processed =
                    voxid::io::AudioIoDriver::stats(driver).callbacks_processed;
            }
            self.io_stall_monitor.last_progress_at = Instant::now() - elapsed;
        }
        #[cfg(target_family = "wasm")]
        {
            let _ = elapsed;
        }
    }

    /// Returns `true` while a background `io_driver` restart is in flight.
    #[must_use]
    pub const fn is_io_driver_restarting(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.monitor_switch_rx.is_some()
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Returns `true` when another restart is queued behind an in-flight restart.
    #[must_use]
    pub const fn is_monitor_switch_pending_restart(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.monitor_switch_pending_restart
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Attaches the platform default OS virtual audio device backend when running
    /// on Linux (PipeWire) or Windows (`WindowsVirtualAudioBackend`).
    pub fn attach_default_virtual_backend(&mut self) {
        #[cfg(target_os = "linux")]
        {
            let (backend, warning) = voxid_pipewire::linux::PipeWireBackend::open_default();
            if let Some(w) = warning {
                self.backend_warnings.push(w);
            }
            self.attach_virtual_backend(Box::new(backend));
        }
        #[cfg(target_os = "windows")]
        {
            let (backend, warning) = voxid::backend::WindowsVirtualAudioBackend::open_default();
            if let Some(w) = warning {
                self.backend_warnings.push(w);
            }
            self.attach_virtual_backend(Box::new(backend));
        }
    }

    /// Attaches an OS virtual audio device backend to the embedded runtime (non-audio thread).
    pub fn attach_virtual_backend(&mut self, backend: Box<dyn voxid::backend::AudioBackend>) {
        if let Some(rt) = &mut self.runtime {
            rt.attach_virtual_backend(backend);
            self.backend_warnings.extend(rt.take_backend_warnings());
        }
    }

    /// Drains non-fatal OS virtual device and audio driver warnings (ADR 0111, ADR 0192).
    pub fn take_warnings(&mut self) -> Vec<String> {
        if let Some(rt) = &mut self.runtime {
            self.backend_warnings.extend(rt.take_backend_warnings());
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(driver) = &mut self.io_driver {
            self.backend_warnings.extend(driver.take_warnings());
        }
        let mut warnings = core::mem::take(&mut self.backend_warnings);
        for w in &warnings {
            crate::degraded::push_recent_io_warning(&mut self.recent_io_warnings, w.clone());
        }
        warnings.append(&mut self.notices);
        // The attached daemon's driver warnings arrive in the cached `IoDiagnostics`; they
        // are already in `recent_io_warnings`, so only the unseen ones are returned (ADR 0111,
        // root ADR 0226). File-source load failures stay in diagnostics only.
        #[cfg(not(target_family = "wasm"))]
        if let Some(diag) = &self.last_attached_io_diagnostics
            && !diag.recent_warnings.is_empty()
        {
            // They also leave the list when the file loads, which must not make the others new.
            let shown: Vec<String> = diag
                .recent_warnings
                .iter()
                .filter(|w| !voxid::diagnostics::is_file_source_warning(w))
                .cloned()
                .collect();
            warnings.extend(unseen_warnings(&self.seen_daemon_warnings, &shown));
            self.seen_daemon_warnings = shown;
        }
        // The callers show the result as an error; this advice stays in diagnostics only.
        warnings.retain(|w| !voxid::diagnostics::is_capture_policy_hint(w));
        warnings
    }

    /// Returns the cached `IoDiagnosticsSnapshot` retrieved from an attached daemon, if any (ADR 0192).
    #[must_use]
    pub fn cached_io_diagnostics(&self) -> Option<&voxid::engine::IoDiagnosticsSnapshot> {
        #[cfg(not(target_family = "wasm"))]
        {
            self.last_attached_io_diagnostics.as_ref()
        }
        #[cfg(target_family = "wasm")]
        {
            None
        }
    }

    /// Returns `true` when the last `IpcRequest::IoDiagnostics` attempt failed over IPC (ADR 0192).
    #[must_use]
    pub const fn io_diagnostics_unavailable_over_ipc(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            self.io_diagnostics_unavailable_over_ipc
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }

    /// Returns `true` when the current platform and injected opener support opening OS privacy
    /// settings panes (ADR 0197).
    #[must_use]
    pub fn os_settings_supported(&self) -> bool {
        self.platform == Platform::MacOs
            && self.mode != RuntimeMode::WasmInProcess
            && self.settings_opener.is_supported()
    }

    /// Returns the non-destructive local or cached `IoDiagnosticsSnapshot` without issuing IPC (ADR 0192, ADR 0197).
    #[must_use]
    pub fn local_io_diagnostics_snapshot(&self) -> Option<voxid::engine::IoDiagnosticsSnapshot> {
        let file_faults: Vec<voxid::engine::FaultedDeviceEntry> = self
            .runtime
            .as_ref()
            .map(|rt| rt.file_source_faults().to_vec())
            .unwrap_or_default();
        let recent_warnings =
            voxid::diagnostics::current_io_warnings(&self.recent_io_warnings, &file_faults);
        #[cfg(not(target_family = "wasm"))]
        {
            if self.mode == RuntimeMode::AttachedClient {
                return self.last_attached_io_diagnostics.clone();
            }
            if let Some(driver) = &self.io_driver {
                use voxid::io::AudioIoDriver;
                let stats = driver.stats();
                let mut faulted_devices = driver.faulted_devices().to_vec();
                for entry in file_faults {
                    faulted_devices.retain(|e| {
                        !(e.device_id == entry.device_id && e.source_kind == entry.source_kind)
                    });
                    faulted_devices.push(entry);
                }
                return Some(voxid::engine::IoDiagnosticsSnapshot {
                    clock_mode: stats.clock_mode,
                    faulted_slots: stats.faulted_slots,
                    recent_warnings,
                    capture_stream_metrics: driver.capture_stream_metrics().to_vec(),
                    faulted_devices,
                });
            }
            if !recent_warnings.is_empty() || !file_faults.is_empty() {
                return Some(voxid::engine::IoDiagnosticsSnapshot {
                    recent_warnings,
                    faulted_devices: file_faults,
                    ..Default::default()
                });
            }
            None
        }
        #[cfg(target_family = "wasm")]
        {
            if !recent_warnings.is_empty() || !file_faults.is_empty() {
                Some(voxid::engine::IoDiagnosticsSnapshot {
                    recent_warnings,
                    faulted_devices: file_faults,
                    ..Default::default()
                })
            } else {
                None
            }
        }
    }

    /// Refreshes the cached `IoDiagnosticsSnapshot` from the attached daemon (or local driver) (ADR 0192).
    pub fn refresh_io_diagnostics(&mut self) -> Option<voxid::engine::IoDiagnosticsSnapshot> {
        #[cfg(not(target_family = "wasm"))]
        if self.mode == RuntimeMode::AttachedClient {
            if !self.is_daemon_silent() && !self.is_background_commit_pending() {
                let answer = self.send_attached_request(&IpcRequest::IoDiagnostics);
                self.apply_io_diagnostics(answer);
            }
            return self.last_attached_io_diagnostics.clone();
        }
        self.local_io_diagnostics_snapshot()
    }

    /// Same as [`Self::refresh_io_diagnostics`] for the attached daemon, but asked when `due` and
    /// applied when the answer has arrived (root ADR 0243).
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn poll_io_diagnostics(&mut self, due: bool) {
        if let Some(answer) =
            self.exchange(PollKind::IoDiagnostics, due, || IpcRequest::IoDiagnostics)
        {
            self.apply_io_diagnostics(answer);
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn apply_io_diagnostics(&mut self, answer: Result<IpcResponse, EngineError>) {
        if self.is_background_commit_pending() {
            // What was known stays shown while the daemon decodes audio files (root ADR 0263).
            if answer.is_err() {
                return;
            }
        } else {
            self.loading_over = None;
        }
        if let Ok(IpcResponse::IoDiagnostics(snap)) = answer {
            self.recent_io_warnings.clear();
            for w in &snap.recent_warnings {
                crate::degraded::push_recent_io_warning(&mut self.recent_io_warnings, w.clone());
            }
            self.io_diagnostics_unavailable_over_ipc = false;
            self.poll.note_master_output_fault(
                snap.faulted_devices
                    .iter()
                    .any(|dev| dev.source_kind == voxid::engine::FaultedSourceKind::MasterOutput),
            );
            self.last_attached_io_diagnostics = Some(snap);
        } else {
            self.last_attached_io_diagnostics = None;
            self.io_diagnostics_unavailable_over_ipc = true;
        }
        self.merge_player_faults();
    }

    /// Shows the faults of the player with those of the daemon (root ADR 0262).
    #[cfg(not(target_family = "wasm"))]
    pub(super) fn merge_player_faults(&mut self) {
        let faults = self.player_status().map(|status| status.faults.clone());
        if let Some(diag) = &mut self.last_attached_io_diagnostics {
            diag.faulted_devices
                .retain(|fault| !is_deck_file(fault.source_kind));
            diag.faulted_devices.extend(faults.unwrap_or_default());
        }
    }

    /// Clears retained recent I/O warnings after a verified healthy recovery (ADR 0192).
    pub fn clear_recent_io_warnings(&mut self) {
        self.recent_io_warnings.clear();
        #[cfg(not(target_family = "wasm"))]
        if let Some(diag) = &mut self.last_attached_io_diagnostics {
            diag.recent_warnings.clear();
        }
    }

    /// Returns a snapshot of retained recent I/O warnings (ADR 0192).
    #[must_use]
    pub fn recent_io_warnings(&self) -> Vec<String> {
        self.recent_io_warnings.iter().cloned().collect()
    }

    /// Collects secrets used to redact diagnostic text and clipboard summaries (ADR 0182, ADR 0192).
    #[must_use]
    pub fn diagnostic_redaction_secrets(&self) -> Vec<String> {
        // The daemon owns the local bridge and its generated token (root ADR 0226).
        voxid::diagnostics::collect_config_secrets(&self.config, None)
    }

    /// Returns `true` when the embedded audio driver (or local runtime file sources, or cached
    /// `AttachedClient` diagnostics) has faulted devices/slots or fell back to `TimerFallback`
    /// despite physical outputs being configured (ADR 0111, ADR 0192, ADR 0197). Never issues
    /// synchronous IPC.
    #[must_use]
    pub fn is_audio_degraded(&self) -> bool {
        if self
            .runtime
            .as_ref()
            .is_some_and(|rt| !rt.file_source_faults().is_empty())
        {
            return true;
        }
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(driver) = &self.io_driver {
                use voxid::io::AudioIoDriver;
                let stats = driver.stats();
                if stats.faulted_slots > 0 || !driver.faulted_devices().is_empty() {
                    return true;
                }
                if stats.clock_mode == voxid::ui_state::IoClockMode::TimerFallback {
                    let planned =
                        voxid::io::select_clock_plan_with_resolver(&self.config, |_| None);
                    if planned.mode != voxid::ui_state::IoClockMode::TimerFallback {
                        return true;
                    }
                }
                return false;
            }
            if self.mode == RuntimeMode::AttachedClient {
                let planned_mode =
                    voxid::io::select_clock_plan_with_resolver(&self.config, |_| None).mode;
                let cached_status = self
                    .last_attached_status
                    .lock()
                    .ok()
                    .and_then(|g| g.clone());
                let is_running = cached_status.as_ref().is_some_and(|s| s.running);
                if let Some(diag) = &self.last_attached_io_diagnostics {
                    if diag.faulted_slots > 0 || !diag.faulted_devices.is_empty() {
                        return true;
                    }
                    if is_running
                        && diag.clock_mode == voxid::ui_state::IoClockMode::TimerFallback
                        && planned_mode != voxid::ui_state::IoClockMode::TimerFallback
                    {
                        return true;
                    }
                }
                if let Some(status) = cached_status
                    && status.running
                    && status.clock_mode == voxid::ui_state::IoClockMode::TimerFallback
                    && planned_mode != voxid::ui_state::IoClockMode::TimerFallback
                {
                    return true;
                }
            }
        }
        false
    }

    /// Returns `true` when the embedded `PlatformAudioIoDriver` or cached `AttachedClient`
    /// daemon state is currently running in `TimerFallback` mode (ADR 0192).
    #[must_use]
    pub fn is_timer_fallback_active(&self) -> bool {
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(driver) = &self.io_driver {
                return driver.uses_timer_thread();
            }
            if self.mode == RuntimeMode::AttachedClient {
                let cached_status = self
                    .last_attached_status
                    .lock()
                    .ok()
                    .and_then(|g| g.clone());
                if cached_status.as_ref().is_some_and(|s| !s.running) {
                    return false;
                }
                if let Some(diag) = &self.last_attached_io_diagnostics
                    && diag.clock_mode == voxid::ui_state::IoClockMode::TimerFallback
                {
                    return true;
                }
                if let Some(status) = cached_status
                    && status.running
                    && status.clock_mode == voxid::ui_state::IoClockMode::TimerFallback
                {
                    return true;
                }
            }
            false
        }
        #[cfg(target_family = "wasm")]
        {
            false
        }
    }
}

/// Returns the entries of `current` that follow the longest suffix of `seen` that `current`
/// starts with. Both are the daemon's recent-warning ring, oldest first (root ADR 0226).
#[cfg(not(target_family = "wasm"))]
#[must_use]
pub(crate) fn unseen_warnings(seen: &[String], current: &[String]) -> Vec<String> {
    let overlap = (0..=seen.len().min(current.len()))
        .rev()
        .find(|&k| seen[seen.len() - k..] == current[..k])
        .unwrap_or(0);
    current[overlap..].to_vec()
}
