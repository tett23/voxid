use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use super::super::waiting::tests::{Daemon, input_mut, virtual_config};
use super::*;
use crate::config::{AudioGraphConfig, InputDevice, RecordingTarget};
use crate::engine::{
    EngineCommand, IpcRequest, IpcResponse, commit_config_on_runtime, config_to_snapshot,
};
use crate::io::driver_with_panicked_thread;

const FRAMES: usize = 128;
/// Blocks in which a stop fades out.
const FADE_BLOCKS: usize = 5;
/// Longest wait for a thread; reached only on a failure.
const PATIENCE: Duration = Duration::from_secs(30);

/// What the devices do when they are opened.
enum Step {
    Open,
    Panic,
    /// Nothing runs afterwards, and the graph comes back or is gone.
    Fail {
        has_graph: bool,
    },
    /// Wait for the step to do.
    Block(Receiver<Step>),
}

/// The devices of a test. They do the next step each time they are opened, and open after the last.
#[derive(Default)]
struct Devices {
    steps: Mutex<VecDeque<Step>>,
    /// Opening this input panics.
    broken_input: Mutex<Option<&'static str>>,
    /// The configuration of each time.
    opened: Mutex<Vec<VoxidConfig>>,
    /// The `System Default` devices that the driver of each time knew.
    default_devices: Mutex<Vec<DefaultDevices>>,
    /// The peaks of the first blocks after the last time, while all inputs get a constant signal.
    peaks: Mutex<Vec<f32>>,
}

impl Devices {
    fn times_opened(&self) -> usize {
        self.opened.lock().unwrap().len()
    }

    fn last_opened(&self) -> VoxidConfig {
        self.opened.lock().unwrap().last().unwrap().clone()
    }

    /// The peak of the first blocks after the last time, without the first `skipped` ones.
    fn peak_after(&self, skipped: usize) -> f32 {
        let peaks = self.peaks.lock().unwrap();
        peaks[skipped..].iter().copied().fold(0.0, f32::max)
    }

    fn last_peak(&self) -> f32 {
        self.peak_after(0)
    }

    fn open(
        &self,
        driver: &mut PlatformAudioIoDriver,
        mut graph: AudioGraph,
        config: &VoxidConfig,
    ) -> IoStartupOutcome {
        self.opened.lock().unwrap().push(config.clone());
        let remembered = driver.default_devices().clone();
        self.default_devices.lock().unwrap().push(remembered);
        let mut step = self.steps.lock().unwrap().pop_front();
        if let Some(Step::Block(then)) = step {
            step = then.recv().ok();
        }
        let broken = *self.broken_input.lock().unwrap();
        let is_broken = |input: &InputDevice| input.enabled && broken == Some(input.id.as_str());
        if config.inputs.iter().any(is_broken) {
            step = Some(Step::Panic);
        }
        let mut unrecovered_graph = None;
        match step.unwrap_or(Step::Open) {
            Step::Open => {
                *self.peaks.lock().unwrap() = peaks_of_first_blocks(&mut graph, config);
                let started = driver.start_timer_fallback(graph, config);
                assert!(started.is_ok());
            }
            Step::Panic => panic!("the test breaks the devices"),
            Step::Fail { has_graph } => unrecovered_graph = has_graph.then_some(graph),
            Step::Block(_) => unreachable!("a block in a block"),
        }
        IoStartupOutcome {
            unrecovered_graph,
            warnings: Vec::new(),
        }
    }
}

fn peaks_of_first_blocks(graph: &mut AudioGraph, config: &VoxidConfig) -> Vec<f32> {
    let signal = [[0.5_f32; 2]; FRAMES];
    let inputs = vec![&signal[..]; config.inputs.len()];
    let mut peaks = Vec::new();
    for _ in 0..60 {
        let mut outputs = vec![[[0.0_f32; 2]; FRAMES]; config.outputs.len()];
        let mut monitor = [[0.0_f32; 2]; FRAMES];
        let mut buses: Vec<&mut [[f32; 2]]> = outputs.iter_mut().map(|bus| &mut bus[..]).collect();
        graph.process_block(&inputs, &mut buses, &mut monitor, FRAMES);
        let samples = outputs.iter().flatten().flatten();
        peaks.push(samples.fold(0.0, |peak: f32, sample| peak.max(sample.abs())));
    }
    peaks
}

/// A daemon with virtual devices, whose turns the test runs at its own times.
struct Live {
    daemon: Daemon,
    io: IoSupervisor,
    devices: Arc<Devices>,
}

impl Live {
    fn new() -> Self {
        Self::with_config(virtual_config())
    }

    fn with_config(cfg: VoxidConfig) -> Self {
        let mut daemon = Daemon::with_config(cfg.clone());
        let mut driver = PlatformAudioIoDriver::new(FRAMES);
        let graph = daemon.runtime.take_graph().unwrap();
        assert!(driver.start_timer_fallback(graph, &cfg).is_ok());
        Self::with_driver(daemon, driver)
    }

    fn with_driver(daemon: Daemon, driver: PlatformAudioIoDriver) -> Self {
        let devices = Arc::new(Devices::default());
        let opened = Arc::clone(&devices);
        let open: OpenDevices =
            Arc::new(move |driver, graph, config, _| opened.open(driver, graph, config));
        let make_driver: MakeDriver = Box::new(|_| PlatformAudioIoDriver::new(FRAMES));
        Self {
            io: IoSupervisor::new(driver, make_driver, open, daemon.now),
            daemon,
            devices,
        }
    }

    fn plan(&self, steps: impl IntoIterator<Item = Step>) {
        self.devices.steps.lock().unwrap().extend(steps);
    }

    /// One turn of the loop, `ms` after the last one.
    fn turn_after(&mut self, ms: u64) {
        self.daemon.now += Duration::from_millis(ms);
        self.daemon.observe();
        let now = self.daemon.now;
        let daemon = &mut self.daemon;
        let mut host = Host {
            path: &daemon.path,
            runtime: &mut daemon.runtime,
            watch: &mut daemon.watch,
            edits: &mut daemon.edits,
            recent_io_warnings: &mut VecDeque::new(),
            logger: &mut daemon.logger,
        };
        let waiting = &mut daemon.waiting;
        self.io.turn(&mut host, waiting, &mut daemon.preview, now);
        let has_to_wait = self.io.has_to_wait();
        waiting.run(&mut host, self.io.driver.as_mut(), has_to_wait, now);
        daemon.preview.tick(&mut daemon.runtime, now);
    }

    fn start_a_recovery(&mut self) {
        let (io, now) = (&mut self.io, self.daemon.now);
        self.daemon
            .with_host(|_, host| io.restart(IoRecoveryTrigger::DeviceLost, host, now));
        assert!(self.io.worker.is_some());
    }

    /// Starts a recovery in which the devices do what is sent, and nothing until then. The audio
    /// thread has ended, so nobody empties the command queue.
    fn start_a_blocked_recovery(&mut self) -> Sender<Step> {
        let (tx, rx) = channel();
        self.plan([Step::Block(rx)]);
        let before = self.devices.times_opened();
        self.start_a_recovery();
        let deadline = Instant::now() + PATIENCE;
        while self.devices.times_opened() == before {
            assert!(Instant::now() < deadline, "the devices are not opened");
            std::thread::sleep(Duration::from_millis(1));
        }
        tx
    }

    /// Lets the worker end and the loop take its result.
    fn end_the_worker(&mut self) {
        let deadline = Instant::now() + PATIENCE;
        while !self.io.worker.as_ref().unwrap().handle.is_finished() {
            assert!(Instant::now() < deadline, "the worker does not end");
            std::thread::sleep(Duration::from_millis(1));
        }
        self.turn_after(10);
    }

    /// Turns until the audio thread has processed a block and has taken what is queued.
    fn assert_plays(&mut self) {
        assert_eq!(self.state(), IoState::Running);
        let blocks = |live: &Self| live.io.driver.as_ref().unwrap().stats().callbacks_processed;
        let before = blocks(self);
        let deadline = Instant::now() + PATIENCE;
        while blocks(self) == before || !self.daemon.runtime.command_room().is_whole {
            assert!(Instant::now() < deadline, "no block is processed");
            std::thread::sleep(Duration::from_millis(2));
            self.turn_after(1);
        }
    }

    fn state(&self) -> IoState {
        self.io.state(self.daemon.now)
    }

    fn request(&mut self, request: IpcRequest) -> IpcResponse {
        self.daemon.io = IoReport {
            state: self.state(),
            faults_before_restart: &[],
        };
        self.daemon.request(request)
    }

    /// The code of a refusal, or `ok`.
    fn answer(&mut self, request: IpcRequest) -> String {
        match self.request(request) {
            IpcResponse::Error { code, .. } => code,
            _ => "ok".to_string(),
        }
    }

    fn commit(&mut self, edit: impl FnOnce(&mut VoxidConfig)) -> String {
        let mut cfg = self.daemon.runtime.config().clone();
        edit(&mut cfg);
        self.answer(IpcRequest::CommitConfig {
            config: Box::new(cfg),
        })
    }

    fn mute(&mut self, id: &str, muted: bool) -> String {
        self.answer(IpcRequest::DevicesMute {
            id: id.to_string(),
            kind: None,
            muted,
        })
    }

    fn status(&mut self) -> crate::telemetry::AudioEngineStatus {
        match self.request(IpcRequest::Status) {
            IpcResponse::Status(status) => status,
            other => panic!("{other:?}"),
        }
    }

    /// Whether the diagnostics say that the loss of the audio has closed a recording.
    fn recording_closed(&mut self) -> bool {
        match self.request(IpcRequest::IoDiagnostics) {
            IpcResponse::IoDiagnostics(diagnostics) => diagnostics.recording_closed,
            other => panic!("{other:?}"),
        }
    }

    /// Loses the audio four times, so that no try is left.
    fn give_up(&mut self) {
        let before = self.devices.times_opened();
        self.start_a_recovery();
        self.end_the_worker();
        self.end_the_worker();
        for delay_ms in [5_000, 30_000] {
            assert_eq!(self.state(), IoState::Rebuilding);
            assert!(!self.status().running);
            self.turn_after(delay_ms - 1);
            assert!(self.io.worker.is_none(), "too early");
            self.turn_after(1);
            self.end_the_worker();
        }
        assert_eq!(self.state(), IoState::GaveUp);
        assert!(!self.status().running);
        assert_eq!(self.devices.times_opened(), before + 4);
    }
}

fn add_input(cfg: &mut VoxidConfig) {
    let mut input = InputDevice::new("a-new", "New");
    input.source_kind = crate::config::InputSourceKind::Virtual;
    cfg.inputs.push(input);
}

/// Every request that starts a sound or a recording.
fn starts() -> Vec<IpcRequest> {
    vec![
        IpcRequest::BgmPlay {
            track_id: None,
            mode: None,
            fade_seconds: None,
        },
        IpcRequest::BgmSwitch {
            track_id: "t".to_string(),
            mode: None,
            fade_seconds: None,
        },
        IpcRequest::FoleyPlay {
            track_id: "t".to_string(),
            playing: true,
        },
        IpcRequest::SeEnqueue {
            queue_id: "q".to_string(),
            button_or_asset_id: "b".to_string(),
        },
        IpcRequest::PreviewPlay {
            path: "/a.wav".to_string(),
        },
        IpcRequest::StartRecording { target: None },
        IpcRequest::SendCommand(EngineCommand::SeEnqueue {
            queue_idx: 0,
            clip_idx: 0,
        }),
        IpcRequest::SendCommand(EngineCommand::FoleyLoopPlay {
            track_idx: 0,
            playing: true,
        }),
    ]
}

#[test]
fn adr0289_i1_panicked_worker_is_rebuilt() {
    let mut live = Live::new();
    let latency = live.io.driver.as_ref().unwrap().stats().latency_metrics;
    let revision = live.daemon.runtime.config_revision();
    live.plan([Step::Panic]);
    live.start_a_recovery();
    live.end_the_worker();
    live.end_the_worker();
    live.assert_plays();
    assert_eq!(live.devices.times_opened(), 2);
    assert!(live.devices.last_peak() > 0.1);
    // Neither the configuration nor the latency changed (A2).
    assert_eq!(live.daemon.runtime.config_revision(), revision);
    let rebuilt = live.io.driver.as_ref().unwrap().stats().latency_metrics;
    assert_eq!(rebuilt, latency);
    let log = live.daemon.log();
    for line in [
        "ERROR io_recovery: lost reason=worker_panicked \
         message=\"the test breaks the devices\" attempt=1 retry_in_ms=0",
        "completed trigger=rebuild",
    ] {
        assert!(log.contains(line), "`{line}` is not in {log}");
    }
}

#[test]
fn adr0289_i1_a2_rebuilt_driver_has_the_configured_blocks() {
    let mut cfg = virtual_config();
    cfg.audio.buffer_frames = 512;
    assert_ne!(cfg.audio, VoxidConfig::default().audio);
    let mut daemon = Daemon::with_config(cfg.clone());
    let make_driver = daemon_driver_maker(
        None,
        #[cfg(target_os = "linux")]
        None,
        false,
    );
    let mut driver = make_driver(&daemon.runtime);
    let graph = daemon.runtime.take_graph().unwrap();
    assert!(driver.start_timer_fallback(graph, &cfg).is_ok());
    let mut live = Live::with_driver(daemon, driver);
    live.io.make_driver = make_driver;
    let timing = |live: &Live| {
        let driver = live.io.driver.as_ref().unwrap();
        (driver.block_frames(), driver.stats().latency_metrics)
    };
    let before = timing(&live);
    assert_eq!((before.0, before.1.actual_buffer_frames), (512, 512));
    live.plan([Step::Panic]);
    live.start_a_recovery();
    live.end_the_worker();
    live.end_the_worker();
    live.assert_plays();
    assert_eq!(live.devices.times_opened(), 2);
    assert_eq!(timing(&live), before);
}

#[test]
fn adr0289_i1_driver_that_does_not_run_is_rebuilt() {
    for has_graph in [true, false] {
        let mut live = Live::new();
        live.plan([Step::Fail { has_graph }]);
        live.start_a_recovery();
        live.end_the_worker();
        live.end_the_worker();
        live.assert_plays();
        assert_eq!(live.devices.times_opened(), 2);
    }

    // The audio thread of the timer mode has panicked by itself.
    let mut daemon = Daemon::with_config(virtual_config());
    daemon.runtime.take_graph();
    let mut live = Live::with_driver(daemon, driver_with_panicked_thread());
    assert_eq!(live.state(), IoState::Rebuilding);
    live.turn_after(10);
    live.end_the_worker();
    live.assert_plays();
    assert!(live.daemon.log().contains("the test breaks the graph"));
}

#[test]
fn adr0289_i2_rebuilds_are_limited() {
    let start = Instant::now();
    let at = |secs| start + Duration::from_secs(secs);
    let mut limiter = RebuildLimiter::default();
    for (secs, wait) in [(0, 0), (1, 5), (7, 30)] {
        let (_, delay) = limiter.next(at(secs)).unwrap();
        assert_eq!(delay, Duration::from_secs(wait));
        limiter.record(at(secs + wait));
    }
    // The rebuilds were at 0 s, 6 s, and 37 s.
    assert_eq!(limiter.next(at(599)), None);
    let third = Some((3, Duration::from_secs(30)));
    assert_eq!(limiter.next(at(600)), third);
    limiter.record(at(630));
    assert_eq!(limiter.next(at(636)), Some((3, Duration::from_secs(30))));
}

#[test]
fn adr0289_i2_gives_up_after_three_rebuilds() {
    let mut live = Live::new();
    *live.devices.broken_input.lock().unwrap() = Some("line");
    live.give_up();
    let opened = live.devices.times_opened();
    live.turn_after(3_600_000);
    assert_eq!(live.state(), IoState::GaveUp);

    // A change that says nothing about the devices is taken in, and starts nothing.
    assert_eq!(
        live.commit(|cfg| input_mut(cfg, "mic").gain_db = -3.0),
        "ok"
    );
    live.turn_after(10);
    assert_eq!(live.state(), IoState::GaveUp);

    // Each change of the devices starts one try.
    assert_eq!(live.commit(add_input), "ok");
    live.turn_after(10);
    live.end_the_worker();
    live.turn_after(60_000);
    assert_eq!(live.state(), IoState::GaveUp);
    assert_eq!(live.devices.times_opened(), opened + 1);

    assert_eq!(
        live.commit(|cfg| input_mut(cfg, "line").enabled = false),
        "ok"
    );
    live.turn_after(10);
    live.end_the_worker();
    live.assert_plays();
    assert_eq!(live.devices.times_opened(), opened + 2);
    let running = live.devices.last_opened();
    let line = running.inputs.iter().find(|input| input.id == "line");
    assert!(!line.unwrap().enabled);
}

#[test]
fn adr0289_i3_off_and_mute_are_silent_after_a_rebuild() {
    let muted_everywhere = |cfg: &VoxidConfig| {
        let mut cfg = cfg.clone();
        for input in &mut cfg.inputs {
            input.mute = true;
        }
        cfg
    };
    for has_node_graph in [false, true] {
        let mut cfg = virtual_config();
        cfg.graph = has_node_graph.then(|| AudioGraphConfig::from_legacy_sends(&cfg));
        let muted = muted_everywhere(&cfg);
        let rebuilt_peak = |cfg: &VoxidConfig, commands: Vec<EngineCommand>| {
            let mut live = Live::with_config(cfg.clone());
            for command in commands {
                live.daemon.command(command);
            }
            live.plan([Step::Panic]);
            live.start_a_recovery();
            live.end_the_worker();
            live.end_the_worker();
            live.assert_plays();
            live.devices.last_peak()
        };
        let off = |id| EngineCommand::SetInputEnabled {
            id: crate::mixer::InputId(id),
            enabled: false,
        };
        let snapshot = EngineCommand::ApplySnapshot(config_to_snapshot(&muted).unwrap());
        assert!(rebuilt_peak(&cfg, Vec::new()) > 0.1);
        assert_eq!(rebuilt_peak(&cfg, vec![off(0), off(1)]), 0.0);
        assert_eq!(rebuilt_peak(&cfg, vec![snapshot]), 0.0);
        assert_eq!(rebuilt_peak(&muted, Vec::new()), 0.0);
    }

    // An OFF that is not in the file, and an ON that is refused, before the loss.
    let mut live = Live::new();
    let (mic, line) = (live.daemon.index("mic"), live.daemon.index("line"));
    let set = |id, enabled| EngineCommand::SetInputEnabled { id, enabled };
    live.daemon.command(set(line, false));
    let block = live.start_a_blocked_recovery();
    live.daemon.command(set(mic, false));
    live.daemon.fill_queue_up();
    let refusal = live.answer(IpcRequest::SendCommand(set(mic, true)));
    assert_eq!(refusal, "command_queue_full");
    block.send(Step::Panic).unwrap();
    live.end_the_worker();
    live.end_the_worker();
    assert_eq!(live.devices.last_peak(), 0.0);
    // The configuration has the last word again.
    for enabled in [false, true] {
        let edit = |cfg: &mut VoxidConfig| input_mut(cfg, "mic").enabled = enabled;
        assert_eq!(live.commit(edit), "ok");
    }
    live.start_a_recovery();
    live.end_the_worker();
    assert!(live.devices.last_peak() > 0.1);
}

#[cfg(target_os = "macos")]
fn physical_config() -> VoxidConfig {
    let mut cfg = virtual_config();
    for input in &mut cfg.inputs {
        input.source_kind = crate::config::InputSourceKind::PhysicalDevice;
        input.driver_device = Some(format!("uid-{}", input.id));
    }
    for output in &mut cfg.outputs {
        output.target_kind = crate::config::OutputTargetKind::PhysicalDevice;
        output.driver_device = Some(format!("uid-{}", output.id));
    }
    cfg
}

#[cfg(target_os = "macos")]
#[test]
fn adr0289_i4_default_device_is_kept() {
    use crate::io::tests::driver_with_remembered_devices;

    let mut cfg = physical_config();
    cfg.monitor_device = Some("System Default".to_string());
    let lost_while = [true, false].map(|is_away| {
        let mut daemon = Daemon::with_config(cfg.clone());
        daemon.runtime.take_graph();
        let driver = driver_with_remembered_devices(&cfg);
        let known = driver.default_devices().clone();
        assert_ne!(known, DefaultDevices::default());
        let mut live = Live::with_driver(daemon, driver);
        if is_away {
            live.plan([Step::Panic, Step::Open]);
            live.start_a_recovery();
            live.end_the_worker();
        } else {
            live.io.driver.as_mut().unwrap().stop().unwrap();
            live.turn_after(10);
        }
        live.end_the_worker();
        assert_eq!(live.state(), IoState::Running);
        let opened = live.devices.default_devices.lock().unwrap();
        (opened.last().unwrap() == &known, opened.len())
    });
    assert_eq!(lost_while, [(true, 2), (true, 1)]);
}

/// The next driver counts its streams from the start, so what was seen of the last one means nothing.
#[cfg(target_os = "macos")]
#[test]
fn adr0289_i4_device_watch_starts_over() {
    use crate::io::tests::driver_with_open_devices;

    let cfg = physical_config();
    let mut daemon = Daemon::with_config(cfg.clone());
    daemon.runtime.take_graph();
    let mut live = Live::with_driver(daemon, driver_with_open_devices(&cfg));
    live.turn_after(10);
    live.io.driver.as_mut().unwrap().lose("line");
    live.turn_after(100);
    assert!(live.io.device_recovery.waits_to_close());
    // Waiting for a lost stream to be closed is a recovery, too.
    assert_eq!(live.state(), IoState::Recovering);

    live.io.driver.as_mut().unwrap().stop().unwrap();
    live.turn_after(10);
    assert!(!live.io.device_recovery.waits_to_close());
    assert!(!live.io.device_recovery.has_seen_a_driver());
    live.end_the_worker();
    assert_eq!(live.state(), IoState::Running);
}

#[test]
fn adr0289_i5_long_recovery_is_a_standstill() {
    let mut live = Live::new();
    let block = live.start_a_blocked_recovery();
    live.turn_after(59_999);
    assert_eq!(live.state(), IoState::Recovering);
    assert!(live.status().running);
    assert_eq!(
        live.commit(|cfg| cfg.audio.buffer_frames = 512),
        "io_recovering"
    );

    live.turn_after(1);
    assert_eq!(live.state(), IoState::Stalled);
    assert!(!live.status().running);
    let revision = live.daemon.runtime.config_revision();
    assert_eq!(live.commit(add_input), "io_recovery_stalled");
    assert_eq!(live.daemon.runtime.config_revision(), revision);
    let ordinary = live.commit(|cfg| input_mut(cfg, "mic").gain_db = -3.0);
    assert_eq!(ordinary, "ok");
    for start in starts() {
        assert_eq!(
            live.answer(start.clone()),
            "io_recovery_stalled",
            "{start:?}"
        );
    }
    let file = |cfg: &mut VoxidConfig| add_input(cfg);
    live.daemon.save(file);
    assert_eq!(live.answer(IpcRequest::ReloadConfig), "io_recovery_stalled");

    // It comes back all the same, which is the end of an ordinary recovery.
    block.send(Step::Open).unwrap();
    live.end_the_worker();
    live.assert_plays();
    assert_eq!(live.devices.times_opened(), 1);
    assert!(live.io.limiter.attempts.is_empty());
    assert_eq!(live.daemon.count_in_log("stalled after_ms=60000"), 1);
    // A change that opens all devices is taken again. The runtime gets the graph for it, so that no
    // device of this machine is opened.
    let graph = live.io.driver.as_mut().unwrap().stop().unwrap().unwrap();
    live.daemon.runtime.restore_graph(graph);
    assert_ne!(live.daemon.runtime.config().audio.buffer_frames, 512);
    assert_eq!(live.commit(|cfg| cfg.audio.buffer_frames = 512), "ok");
}

#[test]
fn adr0289_i6_changes_are_accepted_without_audio() {
    let mut live = Live::new();
    *live.devices.broken_input.lock().unwrap() = Some("line");
    live.give_up();
    let opened = live.devices.times_opened();
    let mic = live.daemon.index("mic");
    for n in 0..1_025 {
        let command = EngineCommand::SetInputMute {
            id: mic,
            muted: n % 2 == 0,
        };
        assert_eq!(live.answer(IpcRequest::SendCommand(command)), "ok");
        assert_eq!(
            live.commit(|cfg| input_mut(cfg, "mic").mute = n % 2 == 0),
            "ok"
        );
    }
    live.turn_after(10);
    assert_eq!(live.devices.times_opened(), opened);

    for start in starts() {
        assert_eq!(live.answer(start.clone()), "audio_stopped", "{start:?}");
    }
    let stops = [
        IpcRequest::SendCommand(EngineCommand::BgmStop {
            mode: crate::config::BgmTransitionMode::Instant,
            fade_seconds: 0.0,
        }),
        IpcRequest::StopRecording,
        IpcRequest::SendCommand(EngineCommand::StopPreview),
    ];
    for stop in stops {
        assert_eq!(live.answer(stop.clone()), "ok", "{stop:?}");
    }

    let edit = |cfg: &mut VoxidConfig| {
        add_input(cfg);
        input_mut(cfg, "line").enabled = false;
    };
    assert_eq!(live.commit(edit), "ok");
    live.turn_after(10);
    live.end_the_worker();
    live.assert_plays();
    let running = live.devices.last_opened();
    assert_eq!(running.inputs.len(), 3);
    assert_eq!(running, *live.daemon.runtime.config());
    // `mic` is muted, `line` is OFF, and `a-new` has no send.
    assert_eq!(live.devices.last_peak(), 0.0);
}

#[test]
fn adr0289_i6_streams_change_any_number_of_times_without_audio() {
    let mut live = Live::new();
    let region = Arc::new(crate::stream_shm::StreamRegion::create().unwrap());
    live.daemon.runtime.attach_stream_region(region);
    *live.devices.broken_input.lock().unwrap() = Some("line");
    live.give_up();
    // More often than swaps may be under way to an audio thread.
    for n in 0..10 {
        let id = format!("deck-{n}");
        let edit = |cfg: &mut VoxidConfig| {
            cfg.inputs.retain(|input| !input.source_kind.is_deck());
            let mut deck = InputDevice::new(&id, "Deck");
            deck.source_kind = crate::config::InputSourceKind::SeQueue;
            cfg.inputs.push(deck);
        };
        assert_eq!(live.commit(edit), "ok");
        assert_eq!(live.daemon.runtime.sync_stream_inputs(), Ok(()), "{n}");
    }
}

#[test]
fn adr0289_i6_mute_without_a_commit_is_in_the_next_graph() {
    let mut live = Live::new();
    *live.devices.broken_input.lock().unwrap() = Some("line");
    live.give_up();
    let id = live.daemon.index("mic");
    let mute = EngineCommand::SetInputMute { id, muted: true };
    assert_eq!(live.answer(IpcRequest::SendCommand(mute)), "ok");
    // The change that starts the try says nothing about the mute.
    assert_eq!(
        live.commit(|cfg| input_mut(cfg, "line").enabled = false),
        "ok"
    );
    live.turn_after(10);
    live.end_the_worker();
    live.assert_plays();
    assert_eq!(live.devices.last_peak(), 0.0);
}

#[test]
fn adr0289_i7_rebuild_waits_for_the_end_of_the_worker() {
    let mut live = Live::new();
    let block = live.start_a_blocked_recovery();
    for _ in 0..3 {
        live.turn_after(600_000);
        assert_eq!(live.state(), IoState::Stalled);
        assert!(live.io.driver.is_none() && live.io.loss.is_none());
    }
    block.send(Step::Panic).unwrap();
    live.end_the_worker();
    live.end_the_worker();
    live.assert_plays();
    assert_eq!(live.devices.times_opened(), 2);
    assert_eq!(live.io.limiter.attempts.len(), 1);
}

#[test]
fn adr0289_i8_recording_is_closed_and_not_resumed() {
    // The test is the audio thread, so that it knows what was recorded.
    let mut daemon = Daemon::with_config(virtual_config());
    let signal = [[0.5_f32; 2]; FRAMES];
    let target = Some(RecordingTarget::OutputBus {
        id: "main".to_string(),
    });
    daemon.accept(IpcRequest::StartRecording { target });
    let mut played = Vec::new();
    for _ in 0..50 {
        let (mut main, mut monitor) = ([[0.0_f32; 2]; FRAMES], [[0.0_f32; 2]; FRAMES]);
        let inputs = [&signal[..]; 2];
        let runtime = &mut daemon.runtime;
        runtime.process_block(&inputs, &mut [&mut main], &mut monitor, FRAMES);
        played.extend(main);
    }
    assert!(played.iter().flatten().any(|sample| sample.abs() > 0.1));
    daemon.runtime.take_graph();
    let mut live = Live::with_driver(daemon, PlatformAudioIoDriver::new(FRAMES));
    live.turn_after(10);
    assert!(live.recording_closed());
    let status = live.status();
    assert!(!status.recording_active && status.recording_error.is_none());
    let path = status.recording_output_path.unwrap();
    let bytes = std::fs::read(path).unwrap();
    let samples: Vec<f32> = bytes[crate::recording::write_wav_header_bytes(0).len()..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|sample| f32::from_le_bytes(*sample))
        .collect();
    assert_eq!(samples, played.as_flattened());
    live.end_the_worker();
    live.assert_plays();
    assert!(!live.status().recording_active);
    assert!(live.daemon.log().contains("stopped because audio stopped"));

    // Lost before anything was recorded, and while the devices are opened.
    let mut live = Live::new();
    live.plan([Step::Panic]);
    live.daemon
        .accept(IpcRequest::StartRecording { target: None });
    live.start_a_recovery();
    live.end_the_worker();
    // The first rebuild begins at once, so there is no turn in which the state tells of the loss.
    assert_eq!(live.state(), IoState::Recovering);
    assert!(live.recording_closed());
    assert_eq!(live.answer(IpcRequest::StopRecording), "ok");
    live.end_the_worker();
    live.assert_plays();
    assert!(!live.status().recording_active);
    // It is told until the next one, and to stop what is closed is no error.
    assert!(live.recording_closed());
    assert_eq!(live.answer(IpcRequest::StopRecording), "ok");
    let unknown = Some(RecordingTarget::Input {
        id: "nothing".to_string(),
    });
    let refused = live.answer(IpcRequest::StartRecording { target: unknown });
    assert_ne!(refused, "ok");
    assert!(live.recording_closed());
    live.daemon
        .accept(IpcRequest::StartRecording { target: None });
    assert!(live.status().recording_active);
    assert!(!live.recording_closed());
    live.daemon.accept(IpcRequest::StopRecording);
    assert!(!live.recording_closed());
    assert_ne!(live.answer(IpcRequest::StopRecording), "ok");
}

#[test]
fn adr0289_i10_stops_are_accepted_during_a_standstill() {
    let mut live = Live::new();
    let block = live.start_a_blocked_recovery();
    live.turn_after(60_000);
    live.daemon.fill_queue_up();
    assert_eq!(live.mute("mic", true), "ok");
    let with_a_new_input = live.commit(|cfg| {
        input_mut(cfg, "line").enabled = false;
        add_input(cfg);
    });
    assert_eq!(with_a_new_input, "only_stops_applied");
    assert!(live.daemon.input("mic").mute && !live.daemon.is_on("line"));
    assert_eq!(live.daemon.runtime.config().inputs.len(), 2);

    block.send(Step::Open).unwrap();
    live.end_the_worker();
    // The graph is the one of before, so they fade out as always, from the first block on.
    assert_eq!(live.devices.peak_after(FADE_BLOCKS), 0.0);
    live.assert_plays();
    assert!(live.io.limiter.attempts.is_empty());
}

#[test]
fn adr0289_i10_scene_and_file_wait_for_the_end_of_a_standstill() {
    let file = |cfg: &mut VoxidConfig| {
        cfg.audio.buffer_frames = 512;
        input_mut(cfg, "mic").gain_db = -3.0;
    };
    let cases = [(true, true), (true, false), (false, true), (false, false)];
    for (returns, is_file_first) in cases {
        let mut live = Live::new();
        let block = live.start_a_blocked_recovery();
        live.turn_after(60_000);
        live.daemon.fill_queue_up();
        if is_file_first {
            live.daemon.save(file);
            live.turn_after(1_000);
        }
        live.daemon.scene("mic");
        live.turn_after(1_000);
        if !is_file_first {
            live.daemon.save(file);
        }
        live.turn_after(1_000);
        assert_eq!(live.mute("line", true), "ok");
        live.turn_after(1_000);
        assert_eq!(live.daemon.gains(), (0.0, 0.0));
        assert_ne!(live.daemon.runtime.config().audio.buffer_frames, 512);

        let step = if returns { Step::Open } else { Step::Panic };
        block.send(step).unwrap();
        live.end_the_worker();
        if !returns {
            live.end_the_worker();
        }
        live.assert_plays();
        live.turn_after(1_000);
        live.assert_plays();
        // What came last counts, and neither undoes the mute.
        let mic = if is_file_first { -20.0 } else { -3.0 };
        let case = format!("returns: {returns}, file first: {is_file_first}");
        assert_eq!(live.daemon.gains(), (mic, 0.0), "{case}");
        let frames = live.daemon.runtime.config().audio.buffer_frames;
        assert_eq!(frames, 512, "{case}");
        assert!(live.daemon.input("line").mute);
        assert_eq!(live.daemon.count_in_log("applied waiting scene"), 1);
    }
}

#[test]
fn adr0287_i5_lost_worker_puts_the_scene_into_the_config() {
    let mut live = Live::new();
    let block = live.start_a_blocked_recovery();
    live.daemon.fill_queue_up();
    live.daemon.scene("mic");
    live.turn_after(10);
    assert_eq!(live.daemon.gains(), (0.0, 0.0));
    block.send(Step::Panic).unwrap();
    live.end_the_worker();
    // Before the rebuild, so the new graph is made with it.
    assert_eq!(live.daemon.gains(), (-20.0, 0.0));
    live.end_the_worker();
    live.assert_plays();
    let opened = live.devices.last_opened();
    assert_eq!(opened, *live.daemon.runtime.config());
    assert_eq!(live.daemon.count_in_log("applied waiting scene `mic`"), 1);
}

#[test]
fn adr0289_i11_end_does_not_wait_for_a_stalled_worker() {
    let limit = Duration::from_millis(50);
    for returns in [true, false] {
        let mut live = Live::new();
        live.daemon
            .accept(IpcRequest::StartRecording { target: None });
        let block = live.start_a_blocked_recovery();
        live.turn_after(60_000);
        live.daemon.fill_queue_up();
        live.daemon.scene("mic");
        let returned = returns.then(|| block.send(Step::Open).unwrap());
        let limit = returned.map_or(limit, |()| PATIENCE);
        let daemon = &mut live.daemon;
        let driver = live.io.end(&mut daemon.runtime, &mut daemon.logger, limit);
        assert_eq!(driver.is_some(), returns);
        assert!(!live.daemon.runtime.has_recording_file());
        // Nothing else happened.
        assert_eq!(live.daemon.gains(), (0.0, 0.0));
        assert_eq!(live.devices.times_opened(), 1);
        drop(block);
    }
}

/// Runs the whole daemon, whose devices never open, or only after its end was requested.
#[cfg(unix)]
#[test]
fn adr0289_i11_shutdown_ends_a_stalled_daemon() {
    use crate::engine::{engine_endpoint, send_ipc_request};
    use std::sync::atomic::{AtomicBool, Ordering};

    for returns in [false, true] {
        let daemon = Daemon::with_config(virtual_config());
        // Short, as the path of a socket must be.
        let dir = tempfile_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let options = super::super::DaemonRunOptions {
            runtime_dir: dir.clone(),
            allow_missing_config: false,
            wait_for_lock: false,
            stop_flag: Arc::new(AtomicBool::new(false)),
            telemetry_shm_spec: Some(format!("file:{}", dir.join("t.shm").display())),
            virtual_shm_file: Some(dir.join("v.shm")),
            process_taps: false,
            log_dir: Some(dir.join("logs")),
        };
        let (path, stop_flag) = (daemon.path.clone(), Arc::clone(&options.stop_flag));
        let (release, blocked) = channel::<()>();
        let blocked = Mutex::new(blocked);
        let (opening_tx, opening) = channel();
        let open: OpenDevices = Arc::new(move |_, graph, _, opening| {
            let _ = opening_tx.send(opening);
            if opening == Opening::Recovery {
                let _ = blocked.lock().unwrap().recv();
            }
            IoStartupOutcome {
                unrecovered_graph: Some(graph),
                warnings: Vec::new(),
            }
        });
        let thread = std::thread::spawn(move || {
            let hooks = super::super::HeadlessDaemonHooks {
                install_stop_handler: Box::new(|_| Ok(())),
                #[cfg(target_os = "linux")]
                open_virtual_backend: Box::new(|| super::super::LinuxVirtualBackend {
                    backend: Box::new(crate::backend::MemoryAudioBackend::default()),
                    ring_arena: Arc::new(crate::backend::VirtualRingArena::new()),
                    warning: None,
                }),
            };
            super::super::run_daemon(&path, options, hooks, open).map_err(|err| err.to_string())
        });
        assert_eq!(opening.recv_timeout(PATIENCE), Ok(Opening::Startup));
        // The first one failed, so the daemon makes the audio anew, and the worker does not return.
        assert_eq!(opening.recv_timeout(PATIENCE), Ok(Opening::Recovery));
        let asked_at = Instant::now();
        let answer = send_ipc_request(engine_endpoint(&dir), &IpcRequest::Shutdown);
        if answer.is_err() {
            stop_flag.store(true, Ordering::SeqCst);
        }
        if returns {
            release.send(()).unwrap();
        }
        while !thread.is_finished() {
            assert!(asked_at.elapsed() < PATIENCE, "the daemon does not end");
            std::thread::sleep(Duration::from_millis(5));
        }
        let elapsed = asked_at.elapsed();
        assert!(matches!(answer, Ok(IpcResponse::Ok)), "{answer:?}");
        assert_eq!(thread.join().unwrap(), Ok(()));
        assert!(returns || elapsed >= WAIT_AT_THE_END);
        assert!(opening.try_recv().is_err(), "opened again");
        drop(release);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(unix)]
fn tempfile_dir() -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNT: AtomicU64 = AtomicU64::new(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    std::path::PathBuf::from("/tmp").join(format!("vx289-{}-{n}", std::process::id()))
}

#[test]
fn adr0287_i1_changes_made_during_a_restart_are_in_the_returned_driver() {
    let mut live = Live::with_config(virtual_config());
    live.start_a_recovery();
    let mut wanted = live.daemon.runtime.config().clone();
    input_mut(&mut wanted, "line").enabled = false;
    wanted.outputs[0].enabled = false;
    commit_config_on_runtime(&mut live.daemon.runtime, wanted, None).unwrap();
    live.end_the_worker();
    let running = live.io.driver.as_ref().unwrap().running_config().unwrap();
    let is_on = |id: &str| running.inputs.iter().any(|i| i.id == id && i.enabled);
    assert!(is_on("mic") && !is_on("line"));
    assert!(!running.outputs[0].enabled);
}
