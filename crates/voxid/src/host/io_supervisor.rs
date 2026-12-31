//! The I/O driver in the daemon loop: opens lost devices again on another thread, and makes the
//! audio anew when that fails (root ADR 0124, root ADR 0259, root ADR 0289).

use std::collections::VecDeque;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::config::VoxidConfig;
use crate::diagnostics::{DiagLogLevel, IoRecoveryTrigger, panic_message};
use crate::engine::{
    AudioEngineRuntime, AudioGraph, EngineReconciler, FaultedDeviceEntry, IoState,
};
use crate::file_source::SymphoniaAudioDecoder;
use crate::io::{
    AudioIoDriver, DefaultDevices, IoStallMonitor, IoStartupOutcome, PlatformAudioIoDriver,
};

use super::DaemonLogger;
use super::io_health::{
    DeviceRecovery, drain_io_driver_warnings, finish_io_restart, prepare_daemon_io_driver,
    should_clear_recent_io_warnings,
};
use super::preview::PreviewHost;
use super::waiting::{Host, Waiting};

/// A worker that takes this long is not expected to come back.
const STALLED_AFTER: Duration = Duration::from_secs(60);

/// How long the end of the daemon waits for the worker.
pub(super) const WAIT_AT_THE_END: Duration = Duration::from_secs(2);

const REBUILD_WINDOW: Duration = Duration::from_secs(10 * 60);

/// Waits before the first, the second, and the third rebuild within [`REBUILD_WINDOW`].
const REBUILD_DELAYS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(5),
    Duration::from_secs(30),
];

/// Counts the rebuilds, so that a device that makes the audio fail again and again does not keep
/// the daemon busy.
#[derive(Debug, Default)]
struct RebuildLimiter {
    /// Times of the rebuilds in the last ten minutes.
    attempts: VecDeque<Instant>,
}

impl RebuildLimiter {
    /// The number of the next rebuild and the wait before it, or `None` when there were too many.
    fn next(&mut self, now: Instant) -> Option<(usize, Duration)> {
        self.attempts
            .retain(|at| now.saturating_duration_since(*at) < REBUILD_WINDOW);
        let made = self.attempts.len();
        REBUILD_DELAYS.get(made).map(|delay| (made + 1, *delay))
    }

    fn record(&mut self, now: Instant) {
        self.attempts.push_back(now);
    }
}

/// The audio is lost: no graph plays, and waiting brings none back.
enum Loss {
    Waits {
        until: Instant,
        attempt: usize,
    },
    /// Only a change of the devices starts another rebuild.
    GaveUp {
        config: Box<VoxidConfig>,
        revision: u64,
    },
}

/// Why the audio was lost, for `daemon.log`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LossReason {
    code: &'static str,
    message: Option<String>,
}

/// Whether `next` opens or closes a device, or needs all of them opened again.
fn concerns_devices(before: &VoxidConfig, next: &VoxidConfig) -> bool {
    EngineReconciler::diff(before, next).is_ok_and(|plan| plan.opens_or_closes_devices())
}

/// What a request may want to know about the I/O driver.
#[derive(Clone, Copy, Default)]
pub(super) struct IoReport<'a> {
    pub(super) state: IoState,
    /// Faults of the driver that is away.
    pub(super) faults_before_restart: &'a [FaultedDeviceEntry],
}

/// When the devices are opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Opening {
    Startup,
    Recovery,
}

/// Opens the devices of the configuration and gives them the graph. Tests put their own in place.
pub(super) type OpenDevices = Arc<
    dyn Fn(&mut PlatformAudioIoDriver, AudioGraph, &VoxidConfig, Opening) -> IoStartupOutcome
        + Send
        + Sync,
>;

pub(super) fn open_devices(
    driver: &mut PlatformAudioIoDriver,
    graph: AudioGraph,
    config: &VoxidConfig,
    opening: Opening,
) -> IoStartupOutcome {
    let context = match opening {
        Opening::Startup => "audio driver startup",
        Opening::Recovery => "audio driver recovery",
    };
    #[cfg(target_os = "macos")]
    let device_ready =
        opening == Opening::Startup || crate::io_macos::wait_for_default_output_device().is_some();
    #[cfg(not(target_os = "macos"))]
    let device_ready = true;
    if device_ready {
        return driver.start_with_config_and_fallback(graph, config, context);
    }
    let mut warnings =
        vec!["coreaudiod restart wait timed out; falling back to timer mode".to_string()];
    let mut unrecovered_graph = None;
    if let Err((graph, err)) = driver.start_timer_fallback(graph, config) {
        warnings.push(format!("audio timer fallback failed ({err})"));
        unrecovered_graph = Some(graph);
    }
    driver.record_master_output_missing(config);
    warnings.extend(driver.take_warnings());
    IoStartupOutcome {
        unrecovered_graph,
        warnings,
    }
}

pub(super) struct IoRestartOutcome {
    pub(super) driver: PlatformAudioIoDriver,
    pub(super) restored_graph: Option<AudioGraph>,
    pub(super) warnings: Vec<String>,
}

/// Makes a driver for the devices of the runtime, before anything is open.
pub(super) type MakeDriver = Box<dyn Fn(&AudioEngineRuntime) -> PlatformAudioIoDriver>;

/// How the daemon makes its first driver and each one after a loss.
pub(super) fn daemon_driver_maker(
    virtual_shm_arena: Option<crate::backend::SharedShmArena>,
    #[cfg(target_os = "linux")] virtual_ring_arena: Option<Arc<crate::backend::VirtualRingArena>>,
    process_taps: bool,
) -> MakeDriver {
    Box::new(move |runtime| {
        let mut driver = prepare_daemon_io_driver(
            runtime.config().audio.buffer_frames.max(64) as usize,
            virtual_shm_arena.as_ref(),
            #[cfg(target_os = "linux")]
            virtual_ring_arena.as_ref(),
            #[cfg(target_os = "linux")]
            runtime.virtual_backend_device_ids(),
        );
        #[cfg(target_os = "macos")]
        driver.set_process_taps_enabled(process_taps);
        #[cfg(not(target_os = "macos"))]
        let _ = process_taps;
        #[cfg(any(unix, target_os = "windows"))]
        driver.set_virtual_slots(runtime.virtual_slot_map());
        driver
    })
}

/// The thread that has the driver and the graph while it opens the devices.
struct Worker {
    handle: JoinHandle<IoRestartOutcome>,
    trigger: IoRecoveryTrigger,
    started_at: Instant,
}

impl Worker {
    /// Starts with `new_graph`, or with the one that `driver` has.
    fn start(
        mut driver: PlatformAudioIoDriver,
        new_graph: Option<AudioGraph>,
        config: VoxidConfig,
        open: OpenDevices,
        trigger: IoRecoveryTrigger,
        now: Instant,
    ) -> std::io::Result<Self> {
        let handle = std::thread::Builder::new()
            .name("voxid-io-recovery".to_string())
            .spawn(move || {
                let graph = new_graph.or_else(|| driver.stop().ok().flatten());
                let opened =
                    graph.map(|graph| open(&mut driver, graph, &config, Opening::Recovery));
                let (restored_graph, warnings) = opened.map_or_else(
                    || (None, Vec::new()),
                    |opened| (opened.unrecovered_graph, opened.warnings),
                );
                IoRestartOutcome {
                    driver,
                    restored_graph,
                    warnings,
                }
            })?;
        Ok(Self {
            handle,
            trigger,
            started_at: now,
        })
    }

    fn has_stalled(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started_at) >= STALLED_AFTER
    }

    /// Waits up to `limit` for the end, and returns the driver.
    fn end_within(self, limit: Duration) -> Option<PlatformAudioIoDriver> {
        let deadline = Instant::now() + limit;
        while !self.handle.is_finished() {
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.handle.join().ok().map(|outcome| outcome.driver)
    }
}

pub(super) struct IoSupervisor {
    /// `None` while the worker has it, and after a loss.
    pub(super) driver: Option<PlatformAudioIoDriver>,
    worker: Option<Worker>,
    loss: Option<Loss>,
    /// Why there will be no driver, as far as it is known before the loss is noticed.
    loss_reason: Option<LossReason>,
    limiter: RebuildLimiter,
    /// What `System Default` was opened on, for the next driver.
    default_devices: DefaultDevices,
    faults_before_restart: Vec<FaultedDeviceEntry>,
    is_stall_logged: bool,
    /// The driver was made for a change after the daemon had given up. When that fails, no other
    /// try follows by itself.
    is_only_try: bool,
    device_recovery: DeviceRecovery,
    monitor: IoStallMonitor,
    make_driver: MakeDriver,
    open: OpenDevices,
}

impl IoSupervisor {
    /// `driver` was started already.
    pub(super) fn new(
        driver: PlatformAudioIoDriver,
        make_driver: MakeDriver,
        open: OpenDevices,
        now: Instant,
    ) -> Self {
        let callbacks = driver.stats().callbacks_processed;
        Self {
            driver: Some(driver),
            worker: None,
            loss: None,
            loss_reason: None,
            limiter: RebuildLimiter::default(),
            default_devices: DefaultDevices::default(),
            faults_before_restart: Vec::new(),
            is_stall_logged: false,
            is_only_try: false,
            device_recovery: DeviceRecovery::default(),
            monitor: IoStallMonitor::new(crate::io::coreaudio_restart_generation(), callbacks, now),
            make_driver,
            open,
        }
    }

    pub(super) fn state(&self, now: Instant) -> IoState {
        if let Some(worker) = &self.worker {
            return if worker.has_stalled(now) {
                IoState::Stalled
            } else {
                IoState::Recovering
            };
        }
        if matches!(self.loss, Some(Loss::GaveUp { .. })) {
            return IoState::GaveUp;
        }
        match &self.driver {
            Some(driver) if driver.has_lost_stream() => IoState::Recovering,
            Some(driver) if driver.is_running() => IoState::Running,
            _ => IoState::Rebuilding,
        }
    }

    /// The driver, when it is here, and what a request may want to know about it.
    pub(super) fn driver_and_report(
        &mut self,
        now: Instant,
    ) -> (Option<&mut PlatformAudioIoDriver>, IoReport<'_>) {
        let report = IoReport {
            state: self.state(now),
            faults_before_restart: &self.faults_before_restart,
        };
        (self.driver.as_mut(), report)
    }

    /// Whether changes have to wait, because the worker has the devices or a lost stream is not
    /// closed yet (root ADR 0287).
    pub(super) fn has_to_wait(&self) -> bool {
        self.worker.is_some()
            || self
                .driver
                .as_ref()
                .is_some_and(PlatformAudioIoDriver::has_lost_stream)
    }

    /// One turn of the daemon loop before the requests. Returns whether `config.toml` was taken in.
    pub(super) fn turn(
        &mut self,
        host: &mut Host<'_>,
        waiting: &mut Waiting,
        preview: &mut PreviewHost,
        now: Instant,
    ) -> bool {
        self.receive(host, waiting, now);
        self.notice_loss(host, preview, now);
        self.watch_driver(host, waiting, now);
        self.notice_stall(host, now);
        // What waited goes before the requests (root ADR 0287).
        let has_to_wait = self.has_to_wait();
        let has_file = waiting.run_before_requests(
            host,
            self.driver.as_mut(),
            has_to_wait,
            &mut self.monitor,
            now,
        );
        // After that, so what waited is in the new graph.
        self.rebuild_when_due(host, now);
        has_file
    }

    /// Takes the driver back from the worker when that has ended.
    fn receive(&mut self, host: &mut Host<'_>, waiting: &mut Waiting, now: Instant) {
        let Some(worker) = self.worker.take_if(|worker| worker.handle.is_finished()) else {
            return;
        };
        host.runtime.set_io_stalled(false);
        let elapsed = now.saturating_duration_since(worker.started_at);
        match worker.handle.join() {
            Ok(outcome) if outcome.driver.is_running() => {
                self.is_only_try = false;
                self.driver = Some(finish_io_restart(
                    outcome,
                    (worker.trigger, elapsed),
                    host,
                    &mut self.monitor,
                    now,
                    |driver, host| {
                        waiting.end_recovery(driver, host);
                    },
                ));
            }
            Ok(outcome) => {
                for warning in outcome.warnings {
                    host.logger.warn("io_recovery", &warning);
                    crate::diagnostics::push_recent_io_warning(host.recent_io_warnings, warning);
                }
                self.driver = Some(outcome.driver);
                self.loss_reason = Some(LossReason {
                    code: "devices_not_started",
                    message: None,
                });
            }
            Err(payload) => {
                self.loss_reason = Some(LossReason {
                    code: "worker_panicked",
                    message: Some(panic_message(payload.as_ref()).to_string()),
                });
            }
        }
    }

    /// Gives up a driver that does not run, or that is gone with its thread, and what belongs to it.
    fn notice_loss(&mut self, host: &mut Host<'_>, preview: &mut PreviewHost, now: Instant) {
        let is_running = self
            .driver
            .as_ref()
            .is_some_and(PlatformAudioIoDriver::is_running);
        if is_running || self.worker.is_some() || self.loss.is_some() {
            return;
        }
        // The recording first, while its queue still has what was played.
        close_recording(host.runtime, host.logger);
        if let Some(mut driver) = self.driver.take() {
            let stopped = driver.stop();
            self.loss_reason.get_or_insert_with(|| LossReason {
                code: "driver_stopped",
                message: stopped.err().map(|err| err.to_string()),
            });
            drain_io_driver_warnings(Some(&mut driver), host.recent_io_warnings, host.logger);
            self.default_devices = driver.default_devices().clone();
            self.faults_before_restart = driver.faulted_devices().to_vec();
        }
        if let Err(err) = host.runtime.drop_graph() {
            host.logger.warn("io_recovery", &err.to_string());
        }
        preview.audio_lost();
        self.device_recovery = DeviceRecovery::default();
        let reason = self.loss_reason.take().unwrap_or(LossReason {
            code: "driver_stopped",
            message: None,
        });
        let message = reason
            .message
            .map(|message| format!(" message={message:?}"))
            .unwrap_or_default();
        let is_only_try = std::mem::take(&mut self.is_only_try);
        let next = match self.limiter.next(now).filter(|_| !is_only_try) {
            Some((attempt, wait)) => {
                self.loss = Some(Loss::Waits {
                    until: now + wait,
                    attempt,
                });
                format!(
                    "lost reason={}{message} attempt={attempt} retry_in_ms={}",
                    reason.code,
                    wait.as_millis()
                )
            }
            None => {
                self.loss = Some(Loss::GaveUp {
                    config: Box::new(host.runtime.config().clone()),
                    revision: host.runtime.config_revision(),
                });
                format!("gave_up reason={}{message}", reason.code)
            }
        };
        host.logger.log(DiagLogLevel::Error, "io_recovery", &next);
    }

    fn notice_stall(&mut self, host: &mut Host<'_>, now: Instant) {
        let is_stalled = self.state(now) == IoState::Stalled;
        if is_stalled && !self.is_stall_logged {
            let after = STALLED_AFTER.as_millis();
            host.logger.log(
                DiagLogLevel::Error,
                "io_recovery",
                &format!("stalled after_ms={after}"),
            );
        }
        self.is_stall_logged = is_stalled;
        host.runtime.set_io_stalled(is_stalled);
    }

    /// Makes the graph and the driver anew when it is time, or when the devices were changed after
    /// the daemon has given up.
    fn rebuild_when_due(&mut self, host: &mut Host<'_>, now: Instant) {
        let (attempt, is_only_try) = match &mut self.loss {
            None => return,
            Some(Loss::Waits { until, attempt }) => {
                if now < *until {
                    return;
                }
                (attempt.to_string(), false)
            }
            Some(Loss::GaveUp { config, revision }) => {
                let runtime = &host.runtime;
                if *revision == runtime.config_revision() {
                    return;
                }
                *revision = runtime.config_revision();
                let before = std::mem::replace(&mut **config, runtime.config().clone());
                if !concerns_devices(&before, config) {
                    return;
                }
                ("after_change".to_string(), true)
            }
        };
        self.loss = None;
        self.is_only_try = is_only_try;
        self.limiter.record(now);
        if let Err(err) = host.runtime.make_new_graph() {
            self.loss_reason = Some(LossReason {
                code: "no_graph",
                message: Some(err.to_string()),
            });
            return;
        }
        // From the clips that are decoded already.
        for (id, err) in host.runtime.load_file_sources(&SymphoniaAudioDecoder) {
            host.runtime
                .push_backend_warning(format!("failed to load audio file for `{id}`: {err}"));
        }
        let graph = host.runtime.take_graph();
        let mut driver = (self.make_driver)(host.runtime);
        driver.set_default_devices(self.default_devices.clone());
        host.logger
            .info("io_recovery", &format!("rebuilding attempt={attempt}"));
        self.start_worker(driver, graph, IoRecoveryTrigger::Rebuild, host, now);
    }

    /// Looks for lost devices and for a driver that stands still.
    fn watch_driver(&mut self, host: &mut Host<'_>, waiting: &mut Waiting, now: Instant) {
        let Some(driver) = self.driver.as_mut() else {
            return;
        };
        let restart_generation = crate::io::coreaudio_restart_generation();
        let turn = self.device_recovery.turn(driver, now, host.logger);
        let stats = driver.stats();
        if turn.reopened
            && should_clear_recent_io_warnings(
                !host.runtime.file_source_faults().is_empty(),
                Some(stats),
                host.runtime.config(),
            )
        {
            host.recent_io_warnings.clear();
        }
        // The callbacks pause while AUHAL leaves a lost device. In timer mode the monitor
        // looks only for a coreaudiod restart, which must not wait (root ADR 0259).
        let monitored_mode = if self.device_recovery.waits_to_close() {
            crate::telemetry::IoClockMode::TimerFallback
        } else {
            stats.clock_mode
        };
        let trigger = self
            .monitor
            .evaluate_with_reason(
                monitored_mode,
                stats.callbacks_processed,
                restart_generation,
                now,
                false,
            )
            .or(turn.restart)
            .or_else(|| {
                self.device_recovery
                    .timing_restart(|| driver.output_timing_changed(now))
            });
        // A restart opens the devices as configured now. Otherwise the changes that waited for
        // the lost streams reach the devices here (root ADR 0287).
        if trigger.is_none() && turn.closed_lost_streams {
            waiting.end_closing(driver, host, &mut self.monitor);
        }
        if let Some(trigger) = trigger {
            self.restart(trigger, host, now);
        }
    }

    fn restart(&mut self, trigger: IoRecoveryTrigger, host: &mut Host<'_>, now: Instant) {
        let Some(mut driver) = self.driver.take() else {
            return;
        };
        #[cfg(any(unix, target_os = "windows"))]
        driver.set_virtual_slots(host.runtime.virtual_slot_map());
        self.faults_before_restart = driver.faulted_devices().to_vec();
        // The worker may take the driver along when it panics.
        self.default_devices = driver.default_devices().clone();
        let kind = trigger.kind_str();
        host.logger
            .info("io_recovery", &format!("started trigger={kind}"));
        self.start_worker(driver, None, trigger, host, now);
    }

    fn start_worker(
        &mut self,
        driver: PlatformAudioIoDriver,
        new_graph: Option<AudioGraph>,
        trigger: IoRecoveryTrigger,
        host: &Host<'_>,
        now: Instant,
    ) {
        let config = host.runtime.config().clone();
        let open = Arc::clone(&self.open);
        match Worker::start(driver, new_graph, config, open, trigger, now) {
            Ok(worker) => self.worker = Some(worker),
            // The driver is gone with the thread that did not start.
            Err(err) => {
                self.loss_reason = Some(LossReason {
                    code: "worker_not_started",
                    message: Some(err.to_string()),
                });
            }
        }
    }

    /// The driver for the end of the daemon. Waits up to `limit` for the worker, after the recording
    /// is closed, and brings no change to the devices any more.
    pub(super) fn end(
        &mut self,
        runtime: &mut AudioEngineRuntime,
        logger: &mut DaemonLogger,
        limit: Duration,
    ) -> Option<PlatformAudioIoDriver> {
        if let Some(worker) = self.worker.take() {
            close_recording(runtime, logger);
            self.driver = worker.end_within(limit);
            if self.driver.is_none() {
                logger.warn("io_recovery", "ending without the audio devices");
            }
        }
        self.driver.take()
    }
}

/// Closes the file of a recording, if there is one.
fn close_recording(runtime: &mut AudioEngineRuntime, logger: &mut DaemonLogger) {
    match runtime.close_lost_recording() {
        None => {}
        Some(Ok(summary)) => logger.warn(
            "recording",
            &format!(
                "stopped because audio stopped: frames={} path={}",
                summary.frames_written,
                summary.last_path.display()
            ),
        ),
        Some(Err(err)) => logger.warn("recording", &err.to_string()),
    }
}

#[cfg(test)]
mod tests;
