//! I/O driver preparation, stall recovery, recent I/O warning bookkeeping,
//! and status/diagnostics merging for the engine host (ADR 0124, ADR 0180,
//! ADR 0192).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crate::config::VoxidConfig;
use crate::diagnostics::IoRecoveryTrigger;
use crate::engine::{AudioEngineRuntime, IoDiagnosticsSnapshot, IoState};
use crate::engine::{FaultReasonKind, FaultedSourceKind};
use crate::io::{AudioIoDriver, DeviceKey, OpenDevice, PlatformAudioIoDriver, UsableDevices};
use crate::telemetry::AudioEngineStatus;

use super::DaemonLogger;
use super::device_watch::{DeviceAction, DeviceChange, DeviceWatch, ReopenedDevice};
use super::io_supervisor::{IoReport, IoRestartOutcome};
use super::waiting::Host;

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn prepare_daemon_io_driver(
    block_frames: usize,
    virtual_shm_arena: Option<&crate::backend::SharedShmArena>,
    #[cfg(target_os = "linux")] virtual_ring_arena: Option<&Arc<crate::backend::VirtualRingArena>>,
    #[cfg(target_os = "linux")] virtual_device_ids: &std::collections::BTreeMap<
        (crate::backend::DeviceDirection, String),
        crate::backend::DeviceId,
    >,
) -> PlatformAudioIoDriver {
    let mut driver = PlatformAudioIoDriver::new(block_frames);
    driver.remember_default_devices();
    if let Some(arena) = virtual_shm_arena {
        driver.set_shared_shm_arena(arena.clone());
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

/// Takes the driver and the graph back from the thread that opened the devices. `end_recovery`
/// brings the devices to the changes made meanwhile (root ADR 0287).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn finish_io_restart(
    outcome: IoRestartOutcome,
    (trigger, elapsed): (IoRecoveryTrigger, Duration),
    host: &mut Host<'_>,
    io_stall_monitor: &mut crate::io::IoStallMonitor,
    now: Instant,
    end_recovery: impl FnOnce(&mut PlatformAudioIoDriver, &mut Host<'_>),
) -> PlatformAudioIoDriver {
    for warning in &outcome.warnings {
        host.logger.warn("io_recovery", warning);
        crate::diagnostics::push_recent_io_warning(host.recent_io_warnings, warning.clone());
    }
    if let Some(graph) = outcome.restored_graph {
        host.runtime.restore_graph(graph);
    }
    let mut recovered_driver = outcome.driver;
    let recovered_stats = recovered_driver.stats();
    maybe_clear_recent_io_warnings_after_restart(
        &mut recovered_driver,
        host.runtime.config(),
        &outcome.warnings,
        host.recent_io_warnings,
        host.logger,
    );
    let new_gen = crate::io::coreaudio_restart_generation();
    let kind = trigger.kind_str();
    let trigger_desc = match trigger {
        IoRecoveryTrigger::CoreAudioGenerationBump { from, to } => {
            format!("trigger={kind} old_gen={from} new_gen={to}")
        }
        IoRecoveryTrigger::CallbackStall {
            stalled_ms,
            callbacks_processed,
        } => format!(
            "trigger={kind} stalled_ms={stalled_ms} callbacks={callbacks_processed} new_gen={new_gen}"
        ),
        IoRecoveryTrigger::OutputTimingChanged
        | IoRecoveryTrigger::DeviceLost
        | IoRecoveryTrigger::DeviceReturned
        | IoRecoveryTrigger::Rebuild => format!("trigger={kind} new_gen={new_gen}"),
    };
    host.logger.info(
        "io_recovery",
        &format!(
            "completed {trigger_desc} elapsed_ms={} callbacks={} clock_mode={:?}",
            elapsed.as_millis(),
            recovered_stats.callbacks_processed,
            recovered_stats.clock_mode
        ),
    );
    end_recovery(&mut recovered_driver, host);
    io_stall_monitor.reset(new_gen, recovered_driver.stats().callbacks_processed, now);
    recovered_driver
}

/// Interval of the check for a changed current device, and of the look for returned devices.
const DEVICE_CHECK_INTERVAL: Duration = Duration::from_millis(500);

/// Looks at the audio devices on its own thread while some are missing, because CoreAudio may
/// answer slowly and the daemon loop also answers IPC (root ADR 0259).
struct DeviceProbe {
    stop: Arc<AtomicBool>,
    observations: Receiver<(Instant, UsableDevices)>,
}

impl DeviceProbe {
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, observations) = std::sync::mpsc::channel();
        let stop_probe = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !stop_probe.load(Ordering::Acquire) {
                let at = Instant::now();
                #[cfg(target_os = "macos")]
                let devices = crate::io_macos::usable_device_snapshot();
                #[cfg(not(target_os = "macos"))]
                let devices = UsableDevices::default();
                if tx.send((at, devices)).is_err() {
                    return;
                }
                std::thread::sleep(DEVICE_CHECK_INTERVAL);
            }
        });
        Self { stop, observations }
    }
}

impl Drop for DeviceProbe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// What a turn of [`DeviceRecovery`] found out.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct DeviceRecoveryTurn {
    /// Restart all I/O for this reason.
    pub(super) restart: Option<IoRecoveryTrigger>,
    /// A device was opened again, so older warnings may be over.
    pub(super) reopened: bool,
    /// The lost streams that waited were closed without a restart of the others.
    pub(super) closed_lost_streams: bool,
}

/// Applies the decisions of [`DeviceWatch`] to the I/O driver (root ADR 0259).
#[derive(Default)]
pub(super) struct DeviceRecovery {
    watch: DeviceWatch,
    probe: Option<DeviceProbe>,
    seen_stream_epoch: Option<u64>,
    checked_at: Option<Instant>,
}

impl DeviceRecovery {
    /// Whether the silence of a lost stream explains a callback pause.
    pub(super) const fn waits_to_close(&self) -> bool {
        self.watch.waits_to_close()
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(super) const fn has_seen_a_driver(&self) -> bool {
        self.seen_stream_epoch.is_some()
    }

    /// Restart for a changed output period (root ADR 0285). A pending loss closes its streams
    /// together, and the restart after it reads the period again.
    pub(super) fn timing_restart(
        &self,
        timing_changed: impl FnOnce() -> bool,
    ) -> Option<IoRecoveryTrigger> {
        (!self.waits_to_close() && timing_changed())
            .then_some(IoRecoveryTrigger::OutputTimingChanged)
    }

    /// One turn of the daemon loop while it holds the driver.
    pub(super) fn turn(
        &mut self,
        driver: &mut PlatformAudioIoDriver,
        now: Instant,
        logger: &mut DaemonLogger,
    ) -> DeviceRecoveryTurn {
        let mut turn = DeviceRecoveryTurn::default();
        let streams_changed = self.seen_stream_epoch != Some(driver.stream_epoch());
        if streams_changed {
            self.seen_stream_epoch = Some(driver.stream_epoch());
            for change in self
                .watch
                .rebuild(now, driver.absent_devices(), &driver.open_devices())
            {
                match change {
                    DeviceChange::Missing(device) => {
                        log_not_opened(logger, &device.key, device.uid.as_deref(), &device.reason);
                    }
                    DeviceChange::Reopened(device) => {
                        log_reopened(logger, &device);
                        turn.reopened = true;
                    }
                }
            }
        }

        if streams_changed
            || self
                .checked_at
                .is_none_or(|at| now.saturating_duration_since(at) >= DEVICE_CHECK_INTERVAL)
        {
            self.checked_at = Some(now);
            driver.check_devices();
        }
        for device in driver.take_new_losses() {
            logger.warn(
                "io_device",
                &format!(
                    "lost {} detected_by={}",
                    device_fields(&device.key, device.uid.as_deref()),
                    device.detected_by
                ),
            );
            self.watch.lost(now, device.key, device.uid);
        }

        self.take_observations();
        match self.watch.next_action(now) {
            Some(DeviceAction::RestartAfterLoss) => {
                turn.restart = Some(IoRecoveryTrigger::DeviceLost);
            }
            Some(DeviceAction::RestartAfterReturn) => {
                turn.restart = Some(IoRecoveryTrigger::DeviceReturned);
            }
            Some(DeviceAction::Close(keys)) => {
                for key in &keys {
                    driver.close_lost_stream(key);
                }
                turn.closed_lost_streams = true;
            }
            Some(DeviceAction::Reopen(keys)) => {
                for key in &keys {
                    turn.reopened |= self.reopen(driver, key, logger);
                }
            }
            None => {}
        }
        turn
    }

    fn take_observations(&mut self) {
        if !self.watch.has_missing_devices() {
            self.probe = None;
            return;
        }
        let probe = self.probe.get_or_insert_with(DeviceProbe::start);
        for (at, devices) in probe.observations.try_iter() {
            self.watch.observe(at, &devices);
        }
    }

    fn reopen(
        &mut self,
        driver: &mut PlatformAudioIoDriver,
        key: &DeviceKey,
        logger: &mut DaemonLogger,
    ) -> bool {
        match driver.reopen_stream(key) {
            Ok(()) => {
                let open = driver
                    .open_devices()
                    .into_iter()
                    .find(|device| device.key == *key)
                    .unwrap_or_else(|| OpenDevice {
                        key: key.clone(),
                        uid: None,
                    });
                if let Some(device) = self.watch.reopened(Instant::now(), &open) {
                    log_reopened(logger, &device);
                }
                true
            }
            Err(err) => {
                let reason = err.to_string();
                if self.watch.reopen_failed(Instant::now(), key, &reason) {
                    log_not_opened(logger, key, None, &reason);
                }
                if crate::engine::classify_fault_reason(&reason, false)
                    == FaultReasonKind::PermissionDenied
                {
                    self.watch.give_up(key);
                }
                false
            }
        }
    }
}

fn device_fields(key: &DeviceKey, uid: Option<&str>) -> String {
    format!(
        "kind={:?} id={} device={}",
        key.kind,
        key.id,
        uid.unwrap_or("default")
    )
}

fn log_not_opened(logger: &mut DaemonLogger, key: &DeviceKey, uid: Option<&str>, reason: &str) {
    logger.warn(
        "io_device",
        &format!("not_opened {} reason={reason}", device_fields(key, uid)),
    );
}

fn log_reopened(logger: &mut DaemonLogger, device: &ReopenedDevice) {
    logger.info(
        "io_device",
        &format!(
            "reopened {} missing_ms={}",
            device_fields(&device.key, device.uid.as_deref()),
            device.missing_for.as_millis()
        ),
    );
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn merge_io_driver_stats(
    mut status: AudioEngineStatus,
    io_driver_state: Option<(crate::io::IoDriverStats, bool)>,
    io_state: IoState,
) -> AudioEngineStatus {
    // A stream that is lost or opened again is back soon (root ADR 0289).
    status.running &= matches!(io_state, IoState::Running | IoState::Recovering);
    if let Some((stats, is_running)) = io_driver_state {
        status.clock_mode = stats.clock_mode;
        if !is_running {
            status.running = false;
        }
        if stats.latency_metrics.actual_buffer_frames > 0 {
            status.latency_metrics = stats.latency_metrics;
            status.block_size_frames = stats.latency_metrics.actual_buffer_frames;
            status.estimated_latency_ms = stats
                .latency_metrics
                .total_latency_ms(status.sample_rate_hz);
        }
    }
    status
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn is_unexpected_timer_fallback(
    stats: crate::io::IoDriverStats,
    config: &VoxidConfig,
) -> bool {
    if stats.clock_mode != crate::telemetry::IoClockMode::TimerFallback {
        return false;
    }
    crate::io::select_clock_plan_with_resolver(config, |_| None).mode
        != crate::telemetry::IoClockMode::TimerFallback
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn drain_io_driver_warnings(
    io_driver: Option<&mut PlatformAudioIoDriver>,
    recent_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) -> usize {
    let Some(driver) = io_driver else {
        return 0;
    };
    #[cfg(target_os = "macos")]
    for info in driver.take_io_info() {
        logger.info("io", &info);
    }
    let warnings = driver.take_warnings();
    let count = warnings.len();
    for warning in warnings {
        logger.warn("io", &warning);
        crate::diagnostics::push_recent_io_warning(recent_warnings, warning);
    }
    count
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn should_clear_recent_io_warnings(
    had_new_warnings: bool,
    stats: Option<crate::io::IoDriverStats>,
    config: &VoxidConfig,
) -> bool {
    if had_new_warnings {
        return false;
    }
    let Some(stats) = stats else {
        return false;
    };
    stats.faulted_slots == 0 && !is_unexpected_timer_fallback(stats, config)
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn maybe_clear_recent_io_warnings_after_restart(
    driver: &mut PlatformAudioIoDriver,
    config: &VoxidConfig,
    outcome_warnings: &[String],
    recent_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) {
    let post_count = drain_io_driver_warnings(Some(driver), recent_warnings, logger);
    let had_new_warnings = !outcome_warnings.is_empty() || post_count > 0;
    let stats = driver.stats();
    if should_clear_recent_io_warnings(had_new_warnings, Some(stats), config) {
        recent_warnings.clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn maybe_clear_recent_io_warnings_after_commit(
    runtime: &mut AudioEngineRuntime,
    mut io_driver: Option<&mut PlatformAudioIoDriver>,
    recent_warnings: &mut VecDeque<String>,
    logger: &mut DaemonLogger,
) {
    let backend_warnings = runtime.take_backend_warnings();
    let backend_count = backend_warnings.len();
    for warning in backend_warnings {
        logger.warn("backend", &warning);
        crate::diagnostics::push_recent_io_warning(recent_warnings, warning);
    }
    let io_count = drain_io_driver_warnings(io_driver.as_deref_mut(), recent_warnings, logger);
    let stats = io_driver.as_deref().map(AudioIoDriver::stats);
    if should_clear_recent_io_warnings(
        backend_count > 0 || io_count > 0 || !runtime.file_source_faults().is_empty(),
        stats,
        runtime.config(),
    ) {
        recent_warnings.clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn build_io_diagnostics_snapshot(
    runtime: &AudioEngineRuntime,
    io_driver: Option<&PlatformAudioIoDriver>,
    io: IoReport<'_>,
    recent_warnings: &VecDeque<String>,
) -> IoDiagnosticsSnapshot {
    let (clock_mode, faulted_slots, capture_stream_metrics, mut faulted_devices) = io_driver
        .map_or_else(
            || {
                // The driver is restarting on another thread; its faults are not over yet.
                let faulted_slots = io
                    .faults_before_restart
                    .iter()
                    .filter(|e| e.source_kind == FaultedSourceKind::Input)
                    .count() as u32;
                (
                    crate::telemetry::IoClockMode::default(),
                    faulted_slots,
                    Vec::new(),
                    io.faults_before_restart.to_vec(),
                )
            },
            |driver| {
                let stats = driver.stats();
                (
                    stats.clock_mode,
                    stats.faulted_slots,
                    driver.capture_stream_metrics().to_vec(),
                    driver.faulted_devices().to_vec(),
                )
            },
        );
    for entry in runtime.file_source_faults() {
        faulted_devices
            .retain(|e| !(e.device_id == entry.device_id && e.source_kind == entry.source_kind));
        faulted_devices.push(entry.clone());
    }
    IoDiagnosticsSnapshot {
        io_state: io.state,
        recording_closed: runtime.is_recording_closed_by_loss(),
        clock_mode,
        faulted_slots,
        recent_warnings: crate::diagnostics::current_io_warnings(
            recent_warnings,
            runtime.file_source_faults(),
        ),
        capture_stream_metrics,
        faulted_devices,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::backend::MacOsShmAudioBackend;
    #[cfg(unix)]
    use std::fs;
    #[cfg(unix)]
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::sync::Arc;
    #[cfg(unix)]
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    #[test]
    fn adr0173_i2_a1_prepare_daemon_io_driver_attaches_shared_arena() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos();
        let dir = PathBuf::from("/tmp").join(format!("vx173-cli-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let shm_path = dir.join("voxid-shm-cli-0173");
        let _ = fs::remove_file(&shm_path);

        let backend = MacOsShmAudioBackend::open_file(&shm_path).expect("open_file");
        let arena = backend.shared_arena();

        let driver_with_arena = prepare_daemon_io_driver(
            128,
            Some(&crate::backend::SharedShmArena::Unix(Arc::clone(&arena))),
            #[cfg(target_os = "linux")]
            None,
            #[cfg(target_os = "linux")]
            &std::collections::BTreeMap::new(),
        );
        assert!(
            driver_with_arena
                .virtual_shm_arena()
                .is_some_and(|a| Arc::ptr_eq(a, &arena)),
            "prepare_daemon_io_driver must retain the provided shared ShmArena"
        );

        let driver_without_arena = prepare_daemon_io_driver(
            128,
            None,
            #[cfg(target_os = "linux")]
            None,
            #[cfg(target_os = "linux")]
            &std::collections::BTreeMap::new(),
        );
        assert!(
            driver_without_arena.virtual_shm_arena().is_none(),
            "prepare_daemon_io_driver(None) must leave virtual_shm_arena empty"
        );

        drop(arena);
        drop(backend);
        let _ = fs::remove_file(&shm_path);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn adr0180_i6_a4_merge_io_driver_stats_propagates_latency_and_clock_mode() {
        use crate::io::IoDriverStats;
        use crate::telemetry::{DeviceLatencyMetrics, IoClockMode};

        let base_metrics = DeviceLatencyMetrics {
            actual_buffer_frames: 512,
            ..Default::default()
        };
        let base = AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 512,
            estimated_latency_ms: base_metrics.total_latency_ms(48_000),
            latency_metrics: base_metrics,
            clock_mode: IoClockMode::TimerFallback,
            howling_mode: crate::config::HowlingProtectionMode::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: 3,
        };

        let measured = DeviceLatencyMetrics {
            actual_buffer_frames: 256,
            device_latency_frames: 48,
            safety_offset_frames: 16,
            graph_latency_frames: 128,
            input_device_latency_frames: 32,
            asrc_buffer_frames: 128,
        };
        let stats = IoDriverStats {
            clock_mode: IoClockMode::OutputCallbackDirect,
            latency_metrics: measured,
            ..IoDriverStats::default()
        };

        // Running driver with all 6 non-zero latency fields.
        let merged = merge_io_driver_stats(base.clone(), Some((stats, true)), IoState::Running);
        assert!(merged.running);
        assert_eq!(merged.clock_mode, IoClockMode::OutputCallbackDirect);
        assert_eq!(merged.block_size_frames, 256);
        assert_eq!(merged.latency_metrics, measured);
        let expected_ms = measured.total_latency_ms(48_000);
        assert!((merged.estimated_latency_ms - expected_ms).abs() < 1e-4);
        assert!((merged.estimated_latency_ms - (608.0 * 1000.0 / 48_000.0)).abs() < 1e-3);

        // Stopped driver sets `running = false`.
        let stopped = merge_io_driver_stats(base.clone(), Some((stats, false)), IoState::Running);
        assert!(!stopped.running);
        assert_eq!(stopped.clock_mode, IoClockMode::OutputCallbackDirect);
        assert_eq!(stopped.block_size_frames, 256);
        assert_eq!(stopped.latency_metrics, measured);

        // `actual_buffer_frames == 0` updates `clock_mode` only, preserving base metrics.
        let zero_buf_stats = IoDriverStats {
            clock_mode: IoClockMode::OutputCallbackDirect,
            latency_metrics: DeviceLatencyMetrics::default(),
            ..IoDriverStats::default()
        };
        let zero_buf =
            merge_io_driver_stats(base.clone(), Some((zero_buf_stats, true)), IoState::Running);
        assert!(zero_buf.running);
        assert_eq!(zero_buf.clock_mode, IoClockMode::OutputCallbackDirect);
        assert_eq!(zero_buf.block_size_frames, 512);
        assert_eq!(zero_buf.latency_metrics, base_metrics);
        assert!((zero_buf.estimated_latency_ms - base.estimated_latency_ms).abs() < 1e-4);

        // `None` leaves status untouched.
        let none_merged = merge_io_driver_stats(base.clone(), None, IoState::Recovering);
        assert_eq!(none_merged, base);
    }

    #[test]
    fn adr0259_i9_pending_loss_delays_the_restart_for_a_changed_period() {
        let mut recovery = DeviceRecovery::default();
        assert_eq!(recovery.timing_restart(|| false), None);
        assert_eq!(
            recovery.timing_restart(|| true),
            Some(IoRecoveryTrigger::OutputTimingChanged)
        );
        let key = DeviceKey::new(FaultedSourceKind::Input, "mic");
        recovery.watch.lost(Instant::now(), key, None);
        assert!(recovery.waits_to_close());
        assert_eq!(recovery.timing_restart(|| true), None);
    }

    /// A driver on made-up devices that does all the runtime asks for, and what watches it.
    #[cfg(target_os = "macos")]
    struct Watched {
        runtime: AudioEngineRuntime,
        driver: PlatformAudioIoDriver,
        recovery: DeviceRecovery,
        logger: DaemonLogger,
        now: Instant,
    }

    #[cfg(target_os = "macos")]
    impl Watched {
        fn new(ids: &[&str]) -> Self {
            use crate::config::{OutputDevice, OutputTargetKind};

            crate::io::tests::open_made_up_devices();
            let mut config = VoxidConfig::default();
            config.inputs.extend(ids.iter().map(|id| device_input(id)));
            config.outputs.push(OutputDevice {
                target_kind: OutputTargetKind::PhysicalDevice,
                driver_device: Some("uid-speakers".to_string()),
                ..OutputDevice::new("speakers", "speakers")
            });
            let mode = crate::engine::RuntimeMode::HeadlessDaemon;
            let mut runtime = AudioEngineRuntime::new_in_process(config, mode).unwrap();
            let graph = runtime.take_graph().unwrap();
            let driver = crate::io::tests::driver_on_open_devices(graph, runtime.config());
            let dir = std::env::temp_dir().join(format!("vx279-watched-{}", std::process::id()));
            let logger = DaemonLogger::open(runtime.config(), Some(&dir));
            let mut watched = Self {
                runtime,
                driver,
                recovery: DeviceRecovery::default(),
                logger,
                now: Instant::now(),
            };
            assert_eq!(watched.turn_after(0), DeviceRecoveryTurn::default());
            watched
        }

        fn turn_after(&mut self, ms: u64) -> DeviceRecoveryTurn {
            self.now += Duration::from_millis(ms);
            // In place of the thread that looks at the devices of this machine.
            self.recovery.probe.get_or_insert_with(|| probe_of(None));
            self.recovery
                .turn(&mut self.driver, self.now, &mut self.logger)
        }

        fn commit(&mut self, change: impl FnOnce(&mut VoxidConfig)) {
            let mut next = self.runtime.config().clone();
            change(&mut next);
            let mut io = crate::io::Driven::new(
                &mut self.driver,
                PlatformAudioIoDriver::run_master_callback,
            );
            crate::engine::commit_config_on_runtime(&mut self.runtime, next, Some(&mut io))
                .unwrap();
        }

        /// The devices of `ids` can be used.
        fn plug_in(&mut self, ids: &[&str]) {
            let devices = UsableDevices {
                uids: ids.iter().map(|id| format!("uid-{id}")).collect(),
                ..UsableDevices::default()
            };
            self.recovery.probe = Some(probe_of(Some((self.now, devices))));
        }

        fn waits_for(&self, id: &str) -> bool {
            self.recovery.watch.is_missing(id)
        }

        /// Open inputs by number, and the ones that are at fault.
        fn state(&self) -> (Vec<Option<String>>, Vec<&str>) {
            let faults = self.driver.faulted_devices().iter();
            (
                self.driver.opened_inputs(),
                faults.map(|fault| fault.device_id.as_str()).collect(),
            )
        }
    }

    #[cfg(target_os = "macos")]
    fn probe_of(observation: Option<(Instant, UsableDevices)>) -> DeviceProbe {
        let (tx, observations) = std::sync::mpsc::channel();
        observation
            .into_iter()
            .for_each(|seen| tx.send(seen).unwrap());
        DeviceProbe {
            stop: Arc::default(),
            observations,
        }
    }

    #[cfg(target_os = "macos")]
    fn device_input(id: &str) -> crate::config::InputDevice {
        crate::config::InputDevice {
            source_kind: crate::config::InputSourceKind::PhysicalDevice,
            driver_device: Some(format!("uid-{id}")),
            ..crate::config::InputDevice::new(id, id)
        }
    }

    #[cfg(target_os = "macos")]
    fn uids(ids: &[Option<&str>]) -> Vec<Option<String>> {
        ids.iter().map(|id| id.map(str::to_string)).collect()
    }

    /// While the devices of `b` and `c` are away, `c` is removed and `a` is added before `b`.
    #[cfg(target_os = "macos")]
    #[test]
    fn adr0279_i4_i6_lost_input_comes_back_under_its_new_number() {
        let mut watched = Watched::new(&["b", "c", "d"]);
        watched.driver.lose("b");
        watched.driver.lose("c");
        assert_eq!(watched.turn_after(100), DeviceRecoveryTurn::default());
        assert!(watched.turn_after(3_000).closed_lost_streams);
        let open = uids(&[None, None, Some("opened-in-2")]);
        assert_eq!(watched.state(), (open, vec!["b", "c"]));

        // Nobody waits for `c` any more.
        watched.commit(|config| config.inputs.retain(|input| input.id != "c"));
        watched.turn_after(100);
        assert!(watched.waits_for("b") && !watched.waits_for("c"));

        watched.commit(|config| config.inputs.push(device_input("a")));
        let open = uids(&[Some("uid-a"), None, Some("opened-in-2")]);
        assert_eq!(watched.state(), (open, vec!["b"]));
        assert_eq!(watched.turn_after(100), DeviceRecoveryTurn::default());
        watched.plug_in(&["b", "c"]);
        watched.turn_after(1_500);
        watched.plug_in(&["b", "c"]);
        let turn = watched.turn_after(100);
        assert!(turn.reopened && turn.restart.is_none(), "{turn:?}");
        let open = uids(&[Some("uid-a"), Some("uid-b"), Some("opened-in-2")]);
        assert_eq!(watched.state(), (open, vec![]));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn adr0279_i6_new_input_that_goes_away_at_once_faults_alone() {
        let mut watched = Watched::new(&["b", "c"]);
        watched.commit(|config| config.inputs.push(device_input("a")));
        watched.driver.lose("a");
        assert_eq!(watched.turn_after(1), DeviceRecoveryTurn::default());
        let turn = watched.turn_after(3_000);
        assert!(
            turn.closed_lost_streams && turn.restart.is_none(),
            "{turn:?}"
        );
        let open = uids(&[None, Some("opened-in-0"), Some("opened-in-1")]);
        assert_eq!(watched.state(), (open, vec!["a"]));
    }

    #[test]
    fn adr0259_i11_missing_devices_are_reported_while_restarting() {
        use crate::engine::{FaultedDeviceDirection, FaultedDeviceEntry, RuntimeMode};

        let runtime =
            AudioEngineRuntime::new_in_process(VoxidConfig::default(), RuntimeMode::HeadlessDaemon)
                .unwrap();
        let fault = |id: &str, source_kind| FaultedDeviceEntry {
            device_id: id.to_string(),
            display_name: id.to_string(),
            source_kind,
            direction: Some(FaultedDeviceDirection::Output),
            driver_device: Some(format!("uid-{id}")),
            reason_kind: FaultReasonKind::DeviceNotFound,
            raw_error: String::new(),
        };
        let faults = [
            fault("speakers", FaultedSourceKind::MasterOutput),
            fault("mic", FaultedSourceKind::Input),
        ];

        let io = IoReport {
            faults_before_restart: &faults,
            ..IoReport::default()
        };
        let restarting = build_io_diagnostics_snapshot(&runtime, None, io, &VecDeque::new());
        assert_eq!(restarting.faulted_devices, faults);
        assert_eq!(restarting.faulted_slots, 1);

        // Once the driver is back, only its own faults count.
        let driver = PlatformAudioIoDriver::new(128);
        let restarted =
            build_io_diagnostics_snapshot(&runtime, Some(&driver), io, &VecDeque::new());
        assert_eq!(restarted.faulted_devices, []);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn adr0192_i6_a2_recent_io_warnings_ring_cap_and_clear_rules() {
        use crate::config::{OutputDevice, VoxidConfig};
        use crate::io::IoDriverStats;
        use crate::telemetry::IoClockMode;

        let mut buf = VecDeque::new();
        for i in 0..40 {
            crate::diagnostics::push_recent_io_warning(&mut buf, format!("warn-{i}"));
        }
        assert_eq!(buf.len(), crate::diagnostics::MAX_RECENT_IO_WARNINGS);
        assert_eq!(buf.front().map(String::as_str), Some("warn-8"));
        assert_eq!(buf.back().map(String::as_str), Some("warn-39"));

        let mut cfg = VoxidConfig {
            monitor_device: Some("System Default".to_string()),
            ..Default::default()
        };
        let mut out = OutputDevice::new("out-1", "Main");
        out.target_kind = crate::config::OutputTargetKind::PhysicalDevice;
        out.monitor = true;
        cfg.outputs.push(out);

        let healthy_stats = IoDriverStats {
            clock_mode: IoClockMode::OutputCallbackDirect,
            faulted_slots: 0,
            ..IoDriverStats::default()
        };
        assert!(should_clear_recent_io_warnings(
            false,
            Some(healthy_stats),
            &cfg
        ));
        assert!(!should_clear_recent_io_warnings(
            true,
            Some(healthy_stats),
            &cfg
        ));
        assert!(!should_clear_recent_io_warnings(false, None, &cfg));

        let faulted_stats = IoDriverStats {
            faulted_slots: 1,
            ..healthy_stats
        };
        assert!(!should_clear_recent_io_warnings(
            false,
            Some(faulted_stats),
            &cfg
        ));

        let fallback_stats = IoDriverStats {
            clock_mode: IoClockMode::TimerFallback,
            ..healthy_stats
        };
        assert!(!should_clear_recent_io_warnings(
            false,
            Some(fallback_stats),
            &cfg
        ));
    }

    /// What waits must not wait forever, so every lost stream is closed or restarted in time,
    /// whatever else happens meanwhile.
    #[cfg(target_os = "macos")]
    #[test]
    fn adr0287_i10_lost_streams_do_not_stay_open() {
        use crate::io::tests::{driver_with_open_devices, physical_devices_config};

        // `headphones` is the master output, `speakers` an extra one.
        for (first, second) in [("mic", "guitar"), ("mic", "speakers"), ("speakers", "mic")] {
            let cfg = physical_devices_config().normalized();
            let mut runtime = AudioEngineRuntime::new_in_process(
                cfg.clone(),
                crate::engine::RuntimeMode::HeadlessDaemon,
            )
            .unwrap();
            let mut driver = driver_with_open_devices(&cfg);
            let dir = std::env::temp_dir().join(format!("vx287-lost-{}", std::process::id()));
            let mut logger = DaemonLogger::open(&cfg, Some(&dir));
            // No real device is asked for: neither the thread nor the periodic check runs.
            let (_devices, observations) = std::sync::mpsc::channel();
            let start = Instant::now();
            let mut recovery = DeviceRecovery {
                probe: Some(DeviceProbe {
                    stop: Arc::new(AtomicBool::new(false)),
                    observations,
                }),
                seen_stream_epoch: Some(driver.stream_epoch()),
                ..DeviceRecovery::default()
            };
            driver.lose(first);
            let mut closed_at = None;
            for step in 0..40_u32 {
                let now = start + Duration::from_millis(100) * step;
                if step == 8 {
                    driver.lose(second);
                }
                // A client goes on turning devices off and on.
                let mut next = runtime.config().clone();
                for input in &mut next.inputs {
                    input.enabled = step % 2 == 1;
                }
                crate::engine::commit_config_on_runtime(&mut runtime, next, Some(&mut driver))
                    .unwrap();
                recovery.checked_at = Some(now);
                let turn = recovery.turn(&mut driver, now, &mut logger);
                assert_eq!(turn.restart, None);
                if turn.closed_lost_streams {
                    closed_at = Some(step);
                    break;
                }
                assert!(driver.has_lost_stream());
            }
            assert!(
                closed_at.is_some_and(|step| step <= 30),
                "{first}, {second}: {closed_at:?}"
            );
            assert!(!driver.has_lost_stream(), "{first}, {second}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
