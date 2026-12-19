//! `audio_io` submodule of `GuiEngineBridge` (root ADR 0178).

use super::*;

/// Unified control, persistence, and metering bridge for `voxid-gui`.
/// Outcome of an asynchronous hardware buffer size switch on a background worker thread (ADR 0087).
#[cfg(all(unix, not(target_family = "wasm")))]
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
#[cfg(all(unix, not(target_family = "wasm")))]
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

#[cfg(target_os = "macos")]
pub(super) fn current_coreaudio_restart_generation() -> u64 {
    voxid::io_macos::coreaudio_service_restart_generation()
}

#[cfg(all(unix, not(target_family = "wasm"), not(target_os = "macos")))]
pub(super) fn current_coreaudio_restart_generation() -> u64 {
    0
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) struct MonitorSwitchOutcome {
    driver: voxid::io::PlatformAudioIoDriver,
    restored_graph: Option<voxid::engine::AudioGraph>,
    warnings: Vec<String>,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ShmOpenTarget {
    Default,
    IsolatedFile(PathBuf),
}

#[cfg(target_os = "macos")]
pub(super) fn resolve_shm_open_target(
    runtime_dir: &Path,
    is_test_build: bool,
    explicit_isolated_shm: bool,
    env_shm_file: Option<&std::ffi::OsStr>,
) -> ShmOpenTarget {
    if let Some(raw) = env_shm_file
        && !raw.is_empty()
    {
        let as_str = raw.to_string_lossy();
        let trimmed = as_str.trim();
        if !trimmed.is_empty() {
            if trimmed == "1" || trimmed.eq_ignore_ascii_case("true") {
                return ShmOpenTarget::IsolatedFile(runtime_dir.join("voxid-shm-v1"));
            }
            return ShmOpenTarget::IsolatedFile(PathBuf::from(raw));
        }
    }
    if is_test_build || explicit_isolated_shm {
        return ShmOpenTarget::IsolatedFile(runtime_dir.join("voxid-shm-v1"));
    }
    ShmOpenTarget::Default
}

#[cfg(any(all(unix, not(target_family = "wasm")), target_os = "windows"))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(super) fn new_io_driver_with_shared_shm(
    buffer_frames: usize,
    virtual_shm_arena: Option<&voxid::backend::SharedShmArena>,
) -> voxid::io::PlatformAudioIoDriver {
    let mut driver = voxid::io::PlatformAudioIoDriver::new(buffer_frames);
    if let Some(arena) = virtual_shm_arena {
        driver.set_shared_shm_arena(arena.clone());
    }
    driver
}

#[cfg(all(unix, not(target_family = "wasm")))]
pub(super) fn new_io_driver_with_shm(
    buffer_frames: usize,
    virtual_shm_arena: Option<&Arc<voxid::backend::ShmArena>>,
    #[cfg(target_os = "linux")] virtual_ring_arena: Option<&Arc<voxid::backend::VirtualRingArena>>,
    #[cfg(target_os = "linux")] virtual_device_ids: &std::collections::BTreeMap<
        (voxid::backend::DeviceDirection, String),
        voxid::backend::DeviceId,
    >,
) -> voxid::io::PlatformAudioIoDriver {
    let mut driver = voxid::io::PlatformAudioIoDriver::new(buffer_frames);
    if let Some(arena) = virtual_shm_arena {
        driver.set_virtual_shm_arena(Arc::clone(arena));
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(arena) = virtual_ring_arena {
            driver.set_virtual_ring_arena(Arc::clone(arena));
        }
        driver.set_virtual_device_ids(virtual_device_ids.clone());
    }
    driver
}

#[cfg(any(all(unix, not(target_family = "wasm")), target_os = "windows"))]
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
    #[cfg(all(unix, not(target_family = "wasm")))]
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

        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            let norm = next.normalized();
            self.send_full_config_commit(norm)?;
            let _ = self.save_config_now();
            let _ = self.refresh_io_diagnostics();
            return Ok(self.status());
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
        let recovered_graph = if self.mode == RuntimeMode::EmbeddedInGui
            && let Some(mut driver) = self.io_driver.take()
        {
            use voxid::io::AudioIoDriver;
            driver.stop()?
        } else {
            None
        };

        self.config.audio.buffer_frames = buffer_frames;
        if let Some(rt) = &mut self.runtime {
            rt.update_buffer_frames(buffer_frames)?;
        }

        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::EmbeddedInGui {
            let mut graph_opt =
                recovered_graph.or_else(|| self.runtime.as_mut().and_then(|rt| rt.take_graph()));
            if let Some(ref mut graph) = graph_opt {
                graph.set_max_block_frames(buffer_frames as usize);
            }
            #[cfg(target_os = "linux")]
            let virtual_device_ids = self.current_virtual_device_ids();
            let mut new_driver = new_io_driver_with_shm(
                buffer_frames as usize,
                self.virtual_shm_arena.as_ref(),
                #[cfg(target_os = "linux")]
                self.virtual_ring_arena.as_ref(),
                #[cfg(target_os = "linux")]
                &virtual_device_ids,
            );
            if let Some(graph) = graph_opt
                && let Some(unrecovered) = start_driver_with_fallback(
                    &mut new_driver,
                    graph,
                    &self.config,
                    "audio driver buffer update",
                    &mut self.backend_warnings,
                )
                && let Some(rt) = &mut self.runtime
            {
                rt.restore_graph(unrecovered);
            }
            self.io_driver = Some(new_driver);
        }

        let _ = self.save_config_now();
        Ok(self.status())
    }

    /// Returns `true` while an asynchronous buffer size switch is in progress (ADR 0087).
    #[must_use]
    pub fn has_pending_buffer_switch(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.pending_buffer_switch.is_some()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Starts an asynchronous `PlatformAudioIoDriver` stop/restart on a background worker thread
    /// and returns `Ok(true)` in `EmbeddedInGui` on native Unix, or completes synchronously and
    /// returns `Ok(false)` for `AttachedClient` or `wasm32` (ADR 0087).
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

        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::EmbeddedInGui {
            let old_driver = self.io_driver.take();
            let rt_graph = self.runtime.as_mut().and_then(|rt| rt.take_graph());
            let prev_config = self.config.clone();
            let prev_frames = prev_config.audio.buffer_frames;
            let virtual_shm_arena = self.virtual_shm_arena.clone();
            #[cfg(target_os = "linux")]
            let virtual_ring_arena = self.virtual_ring_arena.clone();
            #[cfg(target_os = "linux")]
            let virtual_device_ids = self.current_virtual_device_ids();
            let (tx, rx) = std::sync::mpsc::channel::<BufferSwitchOutcome>();

            let handle = std::thread::Builder::new()
                .name("voxid-buf-switch".to_string())
                .spawn(move || {
                    let stopped_graph = match old_driver {
                        Some(mut driver) => match voxid::io::AudioIoDriver::stop(&mut driver) {
                            Ok(g) => g,
                            Err(err) => {
                                let _ = tx.send(BufferSwitchOutcome::RolledBack {
                                    restored_frames: prev_frames,
                                    driver: None,
                                    error: err.to_string(),
                                });
                                return;
                            }
                        },
                        None => None,
                    };

                    let Some(mut graph) = stopped_graph.or(rt_graph) else {
                        let new_driver = new_io_driver_with_shm(
                            buffer_frames as usize,
                            virtual_shm_arena.as_ref(),
                            #[cfg(target_os = "linux")]
                            virtual_ring_arena.as_ref(),
                            #[cfg(target_os = "linux")]
                            &virtual_device_ids,
                        );
                        let _ = tx.send(BufferSwitchOutcome::Switched {
                            buffer_frames,
                            driver: new_driver,
                        });
                        return;
                    };

                    graph.set_max_block_frames(buffer_frames as usize);
                    let mut new_driver = new_io_driver_with_shm(
                        buffer_frames as usize,
                        virtual_shm_arena.as_ref(),
                        #[cfg(target_os = "linux")]
                        virtual_ring_arena.as_ref(),
                        #[cfg(target_os = "linux")]
                        &virtual_device_ids,
                    );
                    match new_driver.start_with_config_recoverable(graph, &next_config) {
                        Ok(()) => {
                            let _ = tx.send(BufferSwitchOutcome::Switched {
                                buffer_frames,
                                driver: new_driver,
                            });
                        }
                        Err((mut recovered_graph, err)) => {
                            recovered_graph.set_max_block_frames(prev_frames as usize);
                            let mut prev_driver = new_io_driver_with_shm(
                                prev_frames as usize,
                                virtual_shm_arena.as_ref(),
                                #[cfg(target_os = "linux")]
                                virtual_ring_arena.as_ref(),
                                #[cfg(target_os = "linux")]
                                &virtual_device_ids,
                            );
                            let recovered_driver = match prev_driver
                                .start_with_config_recoverable(recovered_graph, &prev_config)
                            {
                                Ok(()) => Some(prev_driver),
                                Err((fallback_graph, _)) => {
                                    let mut fb_driver = new_io_driver_with_shm(
                                        prev_frames as usize,
                                        virtual_shm_arena.as_ref(),
                                        #[cfg(target_os = "linux")]
                                        virtual_ring_arena.as_ref(),
                                        #[cfg(target_os = "linux")]
                                        &virtual_device_ids,
                                    );
                                    if fb_driver
                                        .start_timer_fallback(fallback_graph, &prev_config)
                                        .is_ok()
                                    {
                                        Some(fb_driver)
                                    } else {
                                        None
                                    }
                                }
                            };
                            let _ = tx.send(BufferSwitchOutcome::RolledBack {
                                restored_frames: prev_frames,
                                driver: recovered_driver,
                                error: err.to_string(),
                            });
                        }
                    }
                })
                .map_err(|e| EngineError::Ipc(format!("spawn buffer switch worker: {e}")))?;

            self.pending_buffer_switch = Some(PendingBufferSwitch {
                target_frames: buffer_frames,
                rx,
                join_handle: Some(handle),
            });
            return Ok(true);
        }

        self.set_buffer_frames(buffer_frames)?;
        Ok(false)
    }

    /// Non-blockingly polls an in-flight asynchronous buffer size switch, updating bridge
    /// state and persisting `config.toml` immediately on success (ADR 0087, ADR 0072).
    pub fn poll_buffer_frames_switch(&mut self) -> Option<BufferSwitchPoll> {
        #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }

    /// Injects a test receiver for an in-flight asynchronous buffer size switch (ADR 0087).
    #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(all(unix, not(target_family = "wasm")))]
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
                let should_poll = self
                    .last_telemetry_poll_at
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(25));
                if should_poll {
                    self.last_telemetry_poll_at = Some(Instant::now());
                    match self.send_attached_request(&IpcRequest::PollTelemetry {
                        epoch: self.attached_telemetry_epoch,
                        since_seq: self.attached_telemetry_seq,
                        max_buckets: 512,
                    }) {
                        Ok(IpcResponse::TelemetryBatch {
                            epoch,
                            latest_seq,
                            buckets,
                        }) => {
                            self.attached_telemetry_epoch = epoch;
                            self.attached_telemetry_seq = latest_seq;
                            for b in buckets {
                                f(b);
                            }
                        }
                        Err(err) => {
                            self.observe_ipc_error(&err);
                        }
                        Ok(_) => {}
                    }
                }
            }
        }
    }

    /// Returns whether an asynchronous monitor-device driver restart is in progress.
    #[must_use]
    pub fn is_monitor_device_switch_in_progress(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.monitor_switch_rx.is_some()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Polls a background monitor-device driver restart and restores `io_driver` on completion.
    pub fn poll_monitor_device_switch(&mut self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    #[cfg(all(unix, not(target_family = "wasm")))]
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
        if self.io_stall_monitor.evaluate(
            stats.clock_mode,
            stats.callbacks_processed,
            generation,
            Instant::now(),
            false,
        ) {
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

    #[cfg(all(unix, not(target_family = "wasm")))]
    pub(super) fn spawn_monitor_driver_restart(
        &mut self,
        mut driver: voxid::io::PlatformAudioIoDriver,
    ) {
        if let Some(ref arena) = self.virtual_shm_arena {
            driver.set_virtual_shm_arena(Arc::clone(arena));
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(ref arena) = self.virtual_ring_arena {
                driver.set_virtual_ring_arena(Arc::clone(arena));
            }
            driver.set_virtual_device_ids(self.current_virtual_device_ids());
        }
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

    #[cfg(all(unix, not(target_family = "wasm")))]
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
        self.config.monitor_device = device.clone();
        self.mark_dirty();
        let res = self.dispatch_command(EngineCommand::SetMonitorDevice(device));
        #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.runtime.is_some() {
            if let Some(driver) = self.io_driver.take() {
                self.spawn_monitor_driver_restart(driver);
            } else if self.monitor_switch_rx.is_some() {
                self.monitor_switch_pending_restart = true;
            }
        } else if self.mode == RuntimeMode::AttachedClient {
            let _ = self.send_attached_request(&IpcRequest::ReloadConfig);
        }
    }

    /// Returns `true` when an in-process `io_driver` is currently held by the bridge.
    #[must_use]
    pub const fn has_io_driver(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.io_driver.is_some()
        }
        #[cfg(target_os = "windows")]
        {
            self.windows_io_driver.is_some()
        }
        #[cfg(not(any(all(unix, not(target_family = "wasm")), target_os = "windows")))]
        {
            false
        }
    }

    /// Returns the active `IoClockMode` of the in-process `io_driver`, if held.
    #[must_use]
    pub fn io_clock_mode(&self) -> Option<voxid::io::IoClockMode> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.io_driver
                .as_ref()
                .map(|d| voxid::io::AudioIoDriver::stats(d).clock_mode)
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }

    /// Test helper to backdate the I/O stall monitor progress timestamp (ADR 0124).
    #[doc(hidden)]
    pub fn backdate_io_stall_for_test(&mut self, elapsed: std::time::Duration) {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            if let Some(driver) = self.io_driver.as_ref() {
                self.io_stall_monitor.last_callbacks_processed =
                    voxid::io::AudioIoDriver::stats(driver).callbacks_processed;
            }
            self.io_stall_monitor.last_progress_at = Instant::now() - elapsed;
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            let _ = elapsed;
        }
    }

    /// Returns `true` while a background `io_driver` restart is in flight.
    #[must_use]
    pub const fn is_io_driver_restarting(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.monitor_switch_rx.is_some()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }

    /// Returns `true` when another restart is queued behind an in-flight restart.
    #[must_use]
    pub const fn is_monitor_switch_pending_restart(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.monitor_switch_pending_restart
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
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
        #[cfg(all(unix, not(target_family = "wasm")))]
        if let Some(driver) = &mut self.io_driver {
            self.backend_warnings.extend(driver.take_warnings());
        }
        #[cfg(target_os = "windows")]
        if let Some(driver) = &mut self.windows_io_driver {
            self.backend_warnings.extend(driver.take_warnings());
        }
        let warnings = core::mem::take(&mut self.backend_warnings);
        for w in &warnings {
            crate::degraded::push_recent_io_warning(&mut self.recent_io_warnings, w.clone());
        }
        warnings
    }

    /// Returns the cached `IoDiagnosticsSnapshot` retrieved from an attached daemon, if any (ADR 0192).
    #[must_use]
    pub fn cached_io_diagnostics(&self) -> Option<&voxid::engine::IoDiagnosticsSnapshot> {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.last_attached_io_diagnostics.as_ref()
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            None
        }
    }

    /// Returns `true` when the last `IpcRequest::IoDiagnostics` attempt failed over IPC (ADR 0192).
    #[must_use]
    pub const fn io_diagnostics_unavailable_over_ipc(&self) -> bool {
        #[cfg(all(unix, not(target_family = "wasm")))]
        {
            self.io_diagnostics_unavailable_over_ipc
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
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
        #[cfg(all(unix, not(target_family = "wasm")))]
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
                    recent_warnings: self.recent_io_warnings.iter().cloned().collect(),
                    capture_stream_metrics: driver.capture_stream_metrics().to_vec(),
                    faulted_devices,
                });
            }
            if !self.recent_io_warnings.is_empty() || !file_faults.is_empty() {
                return Some(voxid::engine::IoDiagnosticsSnapshot {
                    recent_warnings: self.recent_io_warnings.iter().cloned().collect(),
                    faulted_devices: file_faults,
                    ..Default::default()
                });
            }
            None
        }
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            if !self.recent_io_warnings.is_empty() || !file_faults.is_empty() {
                Some(voxid::engine::IoDiagnosticsSnapshot {
                    recent_warnings: self.recent_io_warnings.iter().cloned().collect(),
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
        #[cfg(all(unix, not(target_family = "wasm")))]
        if self.mode == RuntimeMode::AttachedClient {
            return match self.send_attached_request(&IpcRequest::IoDiagnostics) {
                Ok(IpcResponse::IoDiagnostics(snap)) => {
                    self.recent_io_warnings.clear();
                    for w in &snap.recent_warnings {
                        crate::degraded::push_recent_io_warning(
                            &mut self.recent_io_warnings,
                            w.clone(),
                        );
                    }
                    self.io_diagnostics_unavailable_over_ipc = false;
                    self.last_attached_io_diagnostics = Some(snap.clone());
                    Some(snap)
                }
                Ok(_) | Err(_) => {
                    self.last_attached_io_diagnostics = None;
                    self.io_diagnostics_unavailable_over_ipc = true;
                    None
                }
            };
        }
        self.local_io_diagnostics_snapshot()
    }

    /// Clears retained recent I/O warnings after a verified healthy recovery (ADR 0192).
    pub fn clear_recent_io_warnings(&mut self) {
        self.recent_io_warnings.clear();
        #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(all(unix, not(target_family = "wasm")))]
        let generated_token = self
            .local_bridge
            .as_ref()
            .map(LocalBridgeServer::auth_token);
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        let generated_token: Option<&str> = None;
        voxid::diagnostics::collect_config_secrets(&self.config, generated_token)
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
        #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(all(unix, not(target_family = "wasm")))]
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
        #[cfg(not(all(unix, not(target_family = "wasm"))))]
        {
            false
        }
    }
}
