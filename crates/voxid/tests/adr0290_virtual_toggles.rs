//! ON and OFF of a virtual device reach the flag that the driver looks at, and old sound does not
//! come out (docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md).

#![cfg(all(unix, feature = "ipc"))]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use voxid::backend::{
    AudioBackend, AudioBackendError, BackendCapabilities, DeviceId, DeviceLifecycleState,
    MacOsShmAudioBackend, MemoryAudioBackend, SHM_ARENA_INPUT_SLOTS, ShmArena, ShmSlotRegion,
    VirtualDeviceSpec,
};
use voxid::config::{
    InputDevice, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineCommand, EngineReconciler, LiveCommitPayload, ReconcilePlan,
    RuntimeMode, VirtualSlotTable, apply_live_commit_on_runtime, commit_config_on_runtime,
};
use voxid::io::{AudioIoDriver, DirectCallbackProcessor, IoClockMode, PlatformAudioIoDriver};

const FRAMES: usize = 128;
const RING: usize = 8_192;
/// The first slot of the outputs.
const OUT: usize = SHM_ARENA_INPUT_SLOTS;
/// Sound from before, unlike all that the tests play now.
const OLD: f32 = 0.75;
const NEW: f32 = 0.25;

struct TempShm(PathBuf);

impl TempShm {
    fn new(test: &str) -> Self {
        let path = std::env::temp_dir().join(format!("vx290-{test}-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }
}

impl Drop for TempShm {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// One virtual input `in`, which plays into the virtual output `out`. Without physical devices the
/// timer drives the audio.
fn config(input_on: bool, output_on: bool) -> VoxidConfig {
    let mut config = VoxidConfig::default();
    config.audio.buffer_frames = FRAMES as u32;
    let mut input = InputDevice::new("in", "name of in");
    input.source_kind = InputSourceKind::Virtual;
    input.enabled = input_on;
    config.inputs = vec![input];
    let mut output = OutputDevice::new("out", "name of out");
    output.target_kind = OutputTargetKind::Virtual;
    output.enabled = output_on;
    config.outputs = vec![output];
    config.sends = vec![MixerSend {
        input_id: "in".to_string(),
        output_id: "out".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    }];
    config
}

/// The two ways of a change without new streams.
#[derive(Clone, Copy, Debug)]
enum Route {
    CommitConfig,
    LiveCommit,
}

struct Daemon {
    runtime: AudioEngineRuntime,
    driver: PlatformAudioIoDriver,
    arena: Arc<ShmArena>,
    _shm: TempShm,
}

impl Daemon {
    fn start(test: &str, config: &VoxidConfig) -> Self {
        let shm = TempShm::new(test);
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                .expect("runtime");
        let backend = MacOsShmAudioBackend::open_file(&shm.0)
            .expect("open_file")
            .with_slots_from_device_ids();
        let arena = backend.shared_arena();
        runtime.attach_virtual_backend_with_slots(Box::new(backend), VirtualSlotTable::default());
        let mut driver = PlatformAudioIoDriver::new(FRAMES);
        driver.set_virtual_shm_arena(Arc::clone(&arena));
        driver.set_virtual_slots(runtime.virtual_slot_map());
        let graph = runtime.take_graph().expect("graph");
        driver
            .start_with_config_recoverable(graph, runtime.config())
            .map_err(|(_, err)| err)
            .expect("start");
        assert!(driver.uses_timer_thread());
        Self {
            runtime,
            driver,
            arena,
            _shm: shm,
        }
    }

    fn commit(&mut self, route: Route, config: &VoxidConfig) {
        match route {
            Route::CommitConfig => {
                commit_config_on_runtime(&mut self.runtime, config.clone(), Some(&mut self.driver))
                    .expect("commit");
            }
            Route::LiveCommit => {
                let plan = EngineReconciler::diff(self.runtime.config(), config).expect("diff");
                let ReconcilePlan::LiveCommands {
                    commands,
                    output_driver_toggles,
                    input_driver_toggles,
                } = plan
                else {
                    panic!("{plan:?}");
                };
                let toggles = |list: Vec<(usize, bool)>| {
                    list.into_iter().map(|(i, on)| (i as u32, on)).collect()
                };
                let payload = LiveCommitPayload {
                    expected_revision: self.runtime.config_revision(),
                    commands,
                    input_driver_toggles: toggles(input_driver_toggles),
                    output_driver_toggles: toggles(output_driver_toggles),
                };
                apply_live_commit_on_runtime(&mut self.runtime, &payload, Some(&mut self.driver))
                    .expect("live commit")
                    .expect("revision");
            }
        }
        assert_eq!(self.runtime.config(), config);
        assert_eq!(self.runtime.take_backend_warnings(), Vec::<String>::new());
    }

    /// `present`, `enabled` and the name, which the driver shows to the OS.
    fn meta(&self, slot: usize) -> (bool, bool, String) {
        let (_, present, enabled, name) = self
            .arena
            .device_name_slot(slot)
            .unwrap()
            .read_device_meta()
            .expect("published");
        (present, enabled, name)
    }

    fn enabled(&self) -> (bool, bool) {
        (self.meta(0).1, self.meta(OUT).1)
    }

    /// Plays into the input and listens to the output as the driver does, which leaves a device
    /// alone while its flag is off.
    fn is_heard(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let (input_on, output_on) = self.enabled();
            if input_on {
                let _ = self.arena.slot(0).unwrap().write_frames(&[NEW; FRAMES * 2]);
            }
            std::thread::sleep(Duration::from_millis(2));
            let mut out = [0.0; FRAMES * 2];
            if output_on {
                let _ = self
                    .arena
                    .slot(OUT)
                    .unwrap()
                    .read_frames_or_silence(&mut out);
            } else {
                // The flag does not change by itself.
                return false;
            }
            if out.iter().any(|sample| (sample - NEW).abs() < 0.05) {
                return true;
            }
        }
        false
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.driver.stop();
    }
}

#[test]
fn adr0290_i1_i2_a1_devices_that_start_off_have_sound_when_on() {
    for route in [Route::CommitConfig, Route::LiveCommit] {
        let mut daemon = Daemon::start("on", &config(false, false));
        assert_eq!(daemon.enabled(), (false, false));

        daemon.commit(route, &config(true, true));
        assert_eq!(daemon.enabled(), (true, true), "{route:?}");
        assert_eq!(daemon.meta(0), (true, true, "name of in".to_string()));
        assert_eq!(daemon.meta(OUT), (true, true, "name of out".to_string()));
        assert!(daemon.is_heard(), "{route:?}");
    }
}

#[test]
fn adr0290_i1_i2_off_waits_for_one_second_and_on_does_not() {
    for route in [Route::CommitConfig, Route::LiveCommit] {
        let (on, off) = (config(true, true), config(false, false));
        let mut daemon = Daemon::start("off", &on);

        // Back ON before the second is over.
        let before = Instant::now();
        daemon.commit(route, &off);
        daemon
            .runtime
            .sync_virtual_toggles(before + Duration::from_millis(500));
        assert_eq!(daemon.enabled(), (true, true), "{route:?}");
        daemon.commit(route, &on);
        let much_later = Instant::now() + Duration::from_secs(10);
        daemon.runtime.sync_virtual_toggles(much_later);
        assert_eq!(daemon.enabled(), (true, true), "{route:?}");

        let before = Instant::now();
        daemon.commit(route, &off);
        let after = Instant::now();
        daemon
            .runtime
            .sync_virtual_toggles(before + Duration::from_millis(999));
        assert_eq!(daemon.enabled(), (true, true), "{route:?}");
        daemon
            .runtime
            .sync_virtual_toggles(after + Duration::from_secs(1));
        assert_eq!(daemon.meta(0), (true, false, "name of in".to_string()));
        assert_eq!(daemon.meta(OUT), (true, false, "name of out".to_string()));

        daemon.commit(route, &on);
        assert!(daemon.is_heard(), "{route:?}");
    }
}

#[test]
fn adr0290_i1_off_together_with_another_device_waits_too() {
    let mut daemon = Daemon::start("structural", &config(true, true));
    let mut next = config(true, false);
    let mut added = next.outputs[0].clone();
    added.id = "out-2".to_string();
    next.outputs.push(added);
    daemon
        .runtime
        .reload_config(next.clone())
        .expect("reload_config");
    let after = Instant::now();
    // The added one starts OFF at once.
    assert_eq!((daemon.meta(OUT).1, daemon.meta(OUT + 1).1), (true, false));
    daemon
        .runtime
        .sync_virtual_toggles(after + Duration::from_secs(1));
    assert_eq!(daemon.enabled(), (true, false));
}

/// Fails to switch a device while `is_broken`.
struct Flaky {
    inner: MemoryAudioBackend,
    is_broken: Arc<AtomicBool>,
    tries: Arc<AtomicUsize>,
}

impl AudioBackend for Flaky {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
        self.inner.add_device(spec)
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        self.inner.remove_device(id)
    }

    fn rename_device(&mut self, id: DeviceId, name: &str) -> Result<(), AudioBackendError> {
        self.inner.rename_device(id, name)
    }

    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError> {
        self.tries.fetch_add(1, Ordering::Relaxed);
        if self.is_broken.load(Ordering::Relaxed) {
            return Err(AudioBackendError::IpcError("broken".to_string()));
        }
        self.inner.set_device_enabled(id, enabled)
    }

    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
        self.inner.device_state(id)
    }

    fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
        self.inner.list_devices()
    }
}

#[test]
fn adr0290_i1_a_failed_switch_is_tried_again_and_reported_once() {
    for wants_on in [true, false] {
        let is_broken = Arc::new(AtomicBool::new(true));
        let tries = Arc::new(AtomicUsize::new(0));
        let mut runtime = AudioEngineRuntime::new_in_process(
            config(!wants_on, true),
            RuntimeMode::HeadlessDaemon,
        )
        .expect("runtime");
        runtime.attach_virtual_backend(Box::new(Flaky {
            inner: MemoryAudioBackend::new(),
            is_broken: Arc::clone(&is_broken),
            tries: Arc::clone(&tries),
        }));
        runtime.sync_config(config(wants_on, true));
        let start = Instant::now() + Duration::from_secs(1);

        // The loop of the daemon runs 20 times a second.
        for round in 0..20 * 30 {
            runtime.sync_virtual_toggles(start + Duration::from_millis(50 * round));
        }
        let failed = tries.load(Ordering::Relaxed);
        assert!((4..=16).contains(&failed), "ON: {wants_on}, {failed} tries");
        assert_eq!(runtime.take_backend_warnings().len(), 1);

        is_broken.store(false, Ordering::Relaxed);
        for round in 0..20 * 10 {
            runtime.sync_virtual_toggles(start + Duration::from_millis(30_000 + 50 * round));
        }
        assert_eq!(tries.load(Ordering::Relaxed), failed + 1);
        assert_eq!(runtime.virtual_backend_devices()[0].enabled, wants_on);
        assert_eq!(runtime.take_backend_warnings(), Vec::<String>::new());
    }
}

/// The audio callback of a daemon with the devices of `config`, run by the test itself.
struct Callback {
    processor: DirectCallbackProcessor,
    runtime: AudioEngineRuntime,
    arena: Arc<ShmArena>,
    _shm: TempShm,
}

impl Callback {
    /// `before_routes` runs after the devices are published.
    fn new(test: &str, config: &VoxidConfig, before_routes: impl FnOnce(&ShmArena)) -> Self {
        let shm = TempShm::new(test);
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                .expect("runtime");
        let backend = MacOsShmAudioBackend::open_file(&shm.0)
            .expect("open_file")
            .with_slots_from_device_ids();
        let arena = backend.shared_arena();
        runtime.attach_virtual_backend_with_slots(Box::new(backend), VirtualSlotTable::default());
        before_routes(&arena);
        let graph = runtime.take_graph().expect("graph");
        let mut processor = DirectCallbackProcessor::from_config(
            graph,
            config,
            FRAMES,
            IoClockMode::OutputCallbackDirect,
        );
        processor.set_virtual_shm_arena(Arc::clone(&arena), &runtime.virtual_slot_map(), config);
        Self {
            processor,
            runtime,
            arena,
            _shm: shm,
        }
    }

    fn run(&mut self) {
        let mut master = [[0.0; 2]; FRAMES];
        let _ = self.processor.process_callback(None, &mut master);
    }

    fn run_for(&mut self, frames: usize) {
        for _ in 0..frames.div_ceil(FRAMES) {
            self.run();
        }
    }

    fn slot(&self, index: usize) -> &ShmSlotRegion {
        self.arena.slot(index).unwrap()
    }
}

fn read(slot: &ShmSlotRegion, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    let _ = slot.read_frames_or_silence(&mut out);
    out
}

fn has(sound: &[f32], level: f32) -> bool {
    sound.iter().any(|sample| (sample - level).abs() < 0.05)
}

#[test]
fn adr0290_i6_a_reader_that_comes_back_hears_nothing_old() {
    let mut callback = Callback::new("i6", &config(true, true), |_| {});
    // Its last reader left with a full ring.
    assert_eq!(callback.slot(OUT).write_frames(&[OLD; RING * 2]), RING);
    // 200 ms to notice, and one ring to clear.
    callback.run_for(9_600 + RING + FRAMES);
    let heard = read(callback.slot(OUT), RING);
    assert!(!has(&heard, OLD), "{:?}", &heard[..4]);
}

#[test]
fn adr0290_i7_input_from_before_the_route_or_the_switch_is_silent() {
    for starts_on in [true, false] {
        let mut callback = Callback::new("i7", &config(starts_on, true), |arena| {
            if starts_on {
                let slot = arena.slot(0).unwrap();
                assert_eq!(slot.write_frames(&[OLD; RING * 2]), RING);
            }
        });
        if !starts_on {
            callback.run();
            assert_eq!(callback.slot(0).write_frames(&[OLD; RING * 2]), RING);
            callback
                .runtime
                .send_command(EngineCommand::SetInputEnabled {
                    id: voxid::mixer::InputId(0),
                    enabled: true,
                })
                .unwrap();
        }
        let mut heard = Vec::new();
        for _ in 0..(RING / FRAMES + 40) {
            callback.run();
            let _ = callback.slot(0).write_frames(&[NEW; FRAMES * 2]);
            heard.extend(read(callback.slot(OUT), FRAMES));
        }
        assert!(!has(&heard, OLD), "starts on: {starts_on}");
        assert!(has(&heard, NEW), "starts on: {starts_on}");
    }
}

#[test]
fn adr0290_i9_output_that_was_off_for_long_is_not_later_than_before() {
    let mut callback = Callback::new("i9", &config(true, true), |_| {});
    callback.run();
    let _ = read(callback.slot(OUT), FRAMES);
    let unread = |callback: &Callback| {
        let header = &callback.slot(OUT).header;
        header.write_pos.load(Ordering::Acquire) - header.read_pos.load(Ordering::Acquire)
    };
    let before = unread(&callback);

    callback.runtime.sync_config(config(true, false));
    let off_at = Instant::now() + Duration::from_secs(1);
    callback.runtime.sync_virtual_toggles(off_at);
    // Ten seconds, in which the driver does not read.
    callback.run_for(10 * 48_000);
    callback.runtime.sync_config(config(true, true));
    assert!(unread(&callback) <= before + 2 * FRAMES as u64);
    callback.run();
    assert!(unread(&callback) > before);
}

#[test]
fn adr0290_i7_input_that_is_empty_plays_at_once_after_the_switch() {
    let mut callback = Callback::new("i7-empty", &config(false, true), |_| {});
    callback.run();
    callback
        .runtime
        .send_command(EngineCommand::SetInputEnabled {
            id: voxid::mixer::InputId(0),
            enabled: true,
        })
        .unwrap();
    callback.run();
    // Seen by the callback, which reads nothing yet.
    callback.run();
    let mut heard = Vec::new();
    for _ in 0..12 {
        assert_eq!(callback.slot(0).write_frames(&[NEW; FRAMES * 2]), FRAMES);
        callback.run();
        heard.extend(read(callback.slot(OUT), FRAMES));
    }
    assert!(has(&heard, NEW));
}

#[test]
fn adr0290_i10_a4_each_callback_clears_one_block_of_each_of_32_outputs() {
    let mut config = config(true, true);
    config.outputs = (0..32)
        .map(|n| {
            let mut output = config.outputs[0].clone();
            output.id = format!("out-{n:02}");
            output
        })
        .collect();
    config.sends.clear();
    let mut callback = Callback::new("i10", &config, |_| {});
    for slot in OUT..OUT + 32 {
        let written = callback.slot(slot).write_frames(&[OLD; RING * 2]);
        assert_eq!(written, RING);
    }
    let old_frames = |callback: &Callback, slot| {
        let samples = callback.slot(slot).samples_bits.chunks(2);
        samples
            .filter(|frame| f32::from_bits(frame[0].load(Ordering::Relaxed)) == OLD)
            .count()
    };
    let mut before = vec![RING; 32];
    for _ in 0..(9_600 + RING).div_ceil(FRAMES) {
        callback.run();
        for (index, before) in before.iter_mut().enumerate() {
            let now = old_frames(&callback, OUT + index);
            assert!(*before - now <= FRAMES, "{before} to {now}");
            *before = now;
        }
    }
    assert_eq!(before, vec![0; 32]);
}
