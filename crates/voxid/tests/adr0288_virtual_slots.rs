//! Each virtual device keeps one shared memory slot, for its name and for its sound
//! (docs/adr/0288-pin-virtual-device-shared-memory-slots.md).

#![cfg(all(unix, feature = "ipc"))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use voxid::backend::{
    MacOsShmAudioBackend, SHM_ARENA_INPUT_SLOTS, SHM_ARENA_TOTAL_SLOTS, ShmArena, ShmSlotRegion,
};
use voxid::config::{
    InputDevice, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode, VirtualSlotFile, commit_config_on_runtime};
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};

const FRAMES: usize = 128;
const HEARD: f32 = 1e-3;

struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vx288-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn arena(&self) -> PathBuf {
        self.0.join("shm")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn input(id: &str) -> InputDevice {
    let mut input = InputDevice::new(id, format!("name of {id}"));
    input.source_kind = InputSourceKind::Virtual;
    input.enabled = true;
    input
}

fn output(id: &str) -> OutputDevice {
    let mut output = OutputDevice::new(id, format!("name of {id}"));
    output.target_kind = OutputTargetKind::Virtual;
    output.enabled = true;
    output
}

/// Virtual devices only, so that the timer drives the audio. `send` is the only one.
fn config(inputs: &[&str], outputs: &[&str], send: (&str, &str)) -> VoxidConfig {
    let mut config = VoxidConfig::default();
    config.audio.buffer_frames = FRAMES as u32;
    config.inputs = inputs.iter().map(|id| input(id)).collect();
    config.outputs = outputs.iter().map(|id| output(id)).collect();
    config.sends = vec![MixerSend {
        input_id: send.0.to_string(),
        output_id: send.1.to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    }];
    config
}

/// The parts of the daemon that share the slots.
struct Daemon {
    runtime: AudioEngineRuntime,
    driver: PlatformAudioIoDriver,
    file: VirtualSlotFile,
}

impl Daemon {
    fn start(dir: &Path, config: &VoxidConfig) -> Self {
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                .expect("runtime");
        let backend = MacOsShmAudioBackend::open_file(dir.join("shm"))
            .expect("open_file")
            .with_slots_from_device_ids();
        let arena = backend.shared_arena();
        let (file, slots, _) = VirtualSlotFile::open(&dir.join("config.toml"));
        runtime.attach_virtual_backend_with_slots(Box::new(backend), slots);
        assert_eq!(runtime.take_backend_warnings(), Vec::<String>::new());
        let mut driver = PlatformAudioIoDriver::new(FRAMES);
        driver.set_virtual_shm_arena(arena);
        driver.set_virtual_slots(runtime.virtual_slot_map());
        let graph = runtime.take_graph().expect("graph");
        driver
            .start_with_config_recoverable(graph, runtime.config())
            .map_err(|(_, err)| err)
            .expect("start");
        assert!(driver.uses_timer_thread());
        let mut daemon = Self {
            runtime,
            driver,
            file,
        };
        daemon.save();
        daemon
    }

    /// The daemon does it in its loop, and goes on when it fails.
    fn save(&mut self) {
        let _ = self
            .file
            .save_if_changed(self.runtime.virtual_slots().unwrap());
    }

    fn commit(&mut self, config: &VoxidConfig) {
        commit_config_on_runtime(&mut self.runtime, config.clone(), Some(&mut self.driver))
            .expect("commit");
        self.save();
        assert_eq!(self.runtime.take_backend_warnings(), Vec::<String>::new());
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.driver.stop();
    }
}

/// What `Voxid.driver` sees. It knows a device only by the number of its slot.
struct HalView(ShmArena);

impl HalView {
    fn open(dir: &TempDir) -> Self {
        Self(ShmArena::open_existing_file(dir.arena()).expect("arena"))
    }

    /// Slot numbers of the published devices, by the ID in their names.
    fn slots(&self) -> BTreeMap<String, usize> {
        (0..SHM_ARENA_TOTAL_SLOTS)
            .filter_map(|idx| {
                let (_, present, _, name) = self.0.device_name_slot(idx)?.read_device_meta()?;
                let id = name.strip_prefix("name of ")?;
                present.then(|| (id.to_string(), idx))
            })
            .collect()
    }

    fn slot(&self, id: &str) -> &ShmSlotRegion {
        self.0.slot(self.slots()[id]).unwrap()
    }

    /// Takes one block from each of `outputs`, and returns the outputs that had sound in it.
    fn read(&self, outputs: &[(String, usize)]) -> Vec<String> {
        let has_sound = |idx: usize| {
            let mut samples = [0.0_f32; FRAMES * 2];
            let slot = self.0.slot(idx).unwrap();
            slot.read_frames_or_silence(&mut samples);
            samples.iter().any(|sample| sample.abs() > HEARD)
        };
        outputs
            .iter()
            .filter(|(_, idx)| has_sound(*idx))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Plays into the virtual input `source` until some published output has sound, and a little
    /// longer. Returns the outputs with sound.
    fn outputs_with_sound_from(&self, source: &str) -> Vec<String> {
        let source = self.slot(source);
        let outputs: Vec<(String, usize)> = self
            .slots()
            .into_iter()
            .filter(|(_, idx)| *idx >= SHM_ARENA_INPUT_SLOTS)
            .collect();
        let tone = [0.5_f32; FRAMES * 2];
        let mut heard = std::collections::BTreeSet::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut rounds_after_sound = 0;
        while rounds_after_sound < 20 && Instant::now() < deadline {
            source.write_frames(&tone);
            std::thread::sleep(Duration::from_millis(2));
            heard.extend(self.read(&outputs));
            rounds_after_sound += usize::from(!heard.is_empty());
        }
        heard.into_iter().collect()
    }
}

#[test]
fn adr0288_i1_i2_a1_outputs_that_remain_keep_their_sound() {
    const OUTPUTS: [&str; 3] = ["out-3", "out-4", "out-5"];
    for removed in OUTPUTS {
        let remaining: Vec<&str> = OUTPUTS.into_iter().filter(|id| *id != removed).collect();
        for target in &remaining {
            let dir = TempDir::new("outputs");
            let send = ("in-1", *target);
            let mut daemon = Daemon::start(&dir.0, &config(&["in-1"], &OUTPUTS, send));
            let hal = HalView::open(&dir);
            let before = hal.slots();
            daemon.commit(&config(&["in-1"], &remaining, send));
            for id in &remaining {
                assert_eq!(hal.slots()[*id], before[*id], "slot of {id}");
            }
            assert_eq!(
                hal.outputs_with_sound_from("in-1"),
                [*target],
                "without {removed}, sound goes to {target}"
            );
        }
    }
}

#[test]
fn adr0288_i1_i2_a1_inputs_that_remain_keep_their_sound() {
    const INPUTS: [&str; 3] = ["in-1", "in-2", "in-3"];
    for source in &INPUTS[1..] {
        let dir = TempDir::new("inputs");
        let send = (*source, "out-1");
        let mut daemon = Daemon::start(&dir.0, &config(&INPUTS, &["out-1"], send));
        let hal = HalView::open(&dir);
        daemon.commit(&config(&INPUTS[1..], &["out-1"], send));
        assert_eq!(hal.outputs_with_sound_from(source), ["out-1"], "{source}");
    }
}

#[test]
fn adr0288_i1_i2_a_device_that_sorts_first_moves_no_other() {
    let before = ["out-2", "out-3", "out-9"];
    let after = ["out-10", "out-2", "out-3", "out-9"];
    for target in ["out-9", "out-10"] {
        let dir = TempDir::new("sorts-first");
        let mut daemon = Daemon::start(&dir.0, &config(&["in-1"], &before, ("in-1", "out-9")));
        let hal = HalView::open(&dir);
        let slots = hal.slots();
        daemon.commit(&config(&["in-1"], &after, ("in-1", target)));
        for id in before {
            assert_eq!(hal.slots()[id], slots[id], "slot of {id}");
        }
        assert_eq!(hal.outputs_with_sound_from("in-1"), [target]);
    }
}

#[test]
fn adr0288_i2_i4_a_new_device_does_not_take_the_slot_of_a_removed_one() {
    let dir = TempDir::new("new-id");
    let start = config(&["in-1"], &["out-3", "out-4", "out-5"], ("in-1", "out-4"));
    let mut daemon = Daemon::start(&dir.0, &start);
    let hal = HalView::open(&dir);
    let slots = hal.slots();
    daemon.commit(&config(&["in-1"], &["out-4", "out-5"], ("in-1", "out-4")));
    let added = ["out-4", "out-5", "out-6"];
    daemon.commit(&config(&["in-1"], &added, ("in-1", "out-6")));
    assert_eq!(hal.slots()["out-6"], SHM_ARENA_INPUT_SLOTS + 3);
    assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-6"]);
    daemon.commit(&start);
    assert_eq!(hal.slots(), slots, "the same ID goes back to its slot");
}

#[test]
fn adr0288_i3_a2_slots_stay_over_a_restart() {
    let dir = TempDir::new("restart");
    let start = config(&["in-1"], &["out-3", "out-4", "out-5"], ("in-1", "out-5"));
    let remaining = config(&["in-1"], &["out-4", "out-5"], ("in-1", "out-5"));
    let mut daemon = Daemon::start(&dir.0, &start);
    daemon.commit(&remaining);
    let slots = HalView::open(&dir).slots();
    drop(daemon);
    let _daemon = Daemon::start(&dir.0, &remaining);
    let hal = HalView::open(&dir);
    assert_eq!(hal.slots(), slots);
    assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-5"]);
}

#[test]
fn adr0288_i6_a_device_that_comes_back_starts_silent() {
    let dir = TempDir::new("silent");
    let both = config(&["in-1", "in-2"], &["out-1", "out-2"], ("in-1", "out-1"));
    let first = config(&["in-1"], &["out-1"], ("in-1", "out-1"));
    let mut daemon = Daemon::start(&dir.0, &both);
    let hal = HalView::open(&dir);
    let slots = hal.slots();
    daemon.commit(&first);
    let old = [0.9_f32; FRAMES * 2];
    // The daemon stopped, and the OS client did not take the last block. An application wrote
    // into the input until the device went away.
    for id in ["in-2", "out-2"] {
        hal.0.slot(slots[id]).unwrap().write_frames(&old);
    }
    let output = hal.0.slot(slots["out-2"]).unwrap();
    let read_pos = output.header.read_pos.load(Ordering::Acquire);

    daemon.commit(&both);
    assert_eq!(hal.slots(), slots);
    assert_eq!(
        output.header.read_pos.load(Ordering::Acquire),
        read_pos,
        "only the driver moves the read position of an output"
    );
    let input = hal.0.slot(slots["in-2"]).unwrap();
    for slot in [output, input] {
        let mut samples = [1.0_f32; FRAMES * 2];
        slot.read_frames_or_silence(&mut samples);
        assert_eq!(samples, [0.0; FRAMES * 2]);
    }
}

#[test]
fn adr0288_i1_i7_the_last_device_leaves_nothing_behind() {
    let dir = TempDir::new("last");
    let mut daemon = Daemon::start(&dir.0, &config(&["in-1"], &["out-1"], ("in-1", "out-1")));
    let hal = HalView::open(&dir);
    assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-1"]);
    let positions = || -> Vec<u64> {
        let header = |idx| &hal.0.slot(idx).unwrap().header;
        (0..SHM_ARENA_TOTAL_SLOTS)
            .map(|idx| header(idx).write_pos.load(Ordering::Acquire))
            .collect()
    };
    let mut empty = VoxidConfig::default();
    empty.audio.buffer_frames = FRAMES as u32;
    daemon.commit(&empty);
    assert!(hal.slots().is_empty());
    assert!(daemon.runtime.virtual_slot_map().is_empty());
    let before = positions();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(positions(), before);
}

#[test]
fn adr0288_i7_a_device_without_a_route_is_neither_read_nor_written() {
    let dir = TempDir::new("no-route");
    let config = config(&["in-1"], &["out-1"], ("in-1", "out-1"));
    let mut daemon = Daemon::start(&dir.0, &config);
    let hal = HalView::open(&dir);
    let graph = daemon.driver.stop().unwrap().unwrap();
    daemon
        .driver
        .set_virtual_slots(voxid::engine::VirtualSlotMap::new());
    daemon
        .driver
        .start_with_config_recoverable(graph, &config)
        .map_err(|(_, err)| err)
        .unwrap();
    assert!(
        daemon.driver.take_warnings()[0].contains("left out 2 device(s)"),
        "both devices are reported"
    );
    let written = hal.slot("out-1").header.write_pos.load(Ordering::Acquire);
    assert!(hal.slot("in-1").write_frames(&[0.5; FRAMES * 2]) > 0);
    std::thread::sleep(Duration::from_millis(50));
    let input = &hal.slot("in-1").header;
    assert_eq!(
        input.write_pos.load(Ordering::Acquire) - input.read_pos.load(Ordering::Acquire),
        FRAMES as u64
    );
    let output = &hal.slot("out-1").header;
    assert_eq!(output.write_pos.load(Ordering::Acquire), written);
}

#[test]
fn adr0288_i1_i2_i8_slots_stay_while_the_file_is_bad_or_not_writable() {
    let start = config(&["in-1"], &["out-3", "out-4", "out-5"], ("in-1", "out-5"));
    let remaining = config(&["in-1"], &["out-4", "out-5"], ("in-1", "out-5"));
    for text in ["not TOML [", "version = 2\n", "directory"] {
        let dir = TempDir::new("bad-file");
        let path = dir.0.join("virtual-slots.toml");
        if text == "directory" {
            // Neither readable nor replaceable by a file: its old copy is not empty.
            std::fs::create_dir_all(&path).unwrap();
            std::fs::create_dir_all(dir.0.join("virtual-slots.toml.invalid/full")).unwrap();
        } else {
            std::fs::write(&path, text).unwrap();
        }
        let mut daemon = Daemon::start(&dir.0, &start);
        let hal = HalView::open(&dir);
        let before = hal.slots();
        assert_eq!(before["out-3"], SHM_ARENA_INPUT_SLOTS, "{text}");
        daemon.commit(&remaining);
        assert_eq!(hal.slots()["out-5"], before["out-5"], "{text}");
        assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-5"], "{text}");
        if text.starts_with("version") {
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}

#[test]
fn adr0288_i4_i5_i6_a_new_device_reuses_a_slot_only_when_all_have_a_record() {
    let ids: Vec<String> = (0..32).map(|n| format!("out-{n:02}")).collect();
    let all: Vec<&str> = ids.iter().map(String::as_str).collect();
    let dir = TempDir::new("reuse");
    let mut daemon = Daemon::start(&dir.0, &config(&["in-1"], &all, ("in-1", "out-31")));
    let hal = HalView::open(&dir);
    let freed = hal.slots()["out-07"];
    let mut next: Vec<&str> = all.into_iter().filter(|id| *id != "out-07").collect();
    daemon.commit(&config(&["in-1"], &next, ("in-1", "out-31")));
    let slot = hal.0.slot(freed).unwrap();
    slot.write_frames(&[0.9; FRAMES * 2]);

    next.push("x");
    daemon.commit(&config(&["in-1"], &next, ("in-1", "out-31")));
    assert_eq!(hal.slots()["x"], freed);
    assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-31"]);
}

/// Runs the whole daemon until the end of `body`.
#[cfg(target_os = "macos")]
fn with_daemon(dir: &TempDir, body: impl FnOnce()) {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let telemetry = dir.0.join("telemetry.shm");
    let options = voxid::host::DaemonRunOptions {
        runtime_dir: dir.0.join("rt"),
        allow_missing_config: false,
        wait_for_lock: false,
        stop_flag: Arc::clone(&stop_flag),
        telemetry_shm_spec: Some(format!("file:{}", telemetry.display())),
        virtual_shm_file: Some(dir.arena()),
        process_taps: false,
        log_dir: Some(dir.0.join("logs")),
    };
    let path = dir.0.join("config.toml");
    std::thread::scope(|scope| {
        let daemon = scope.spawn(move || {
            let hooks = voxid::host::HeadlessDaemonHooks {
                install_stop_handler: Box::new(|_| Ok(())),
            };
            voxid::host::run_headless_daemon_with(&path, options, hooks)
                .map_err(|err| err.to_string())
        });
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
        stop_flag.store(true, Ordering::SeqCst);
        daemon.join().unwrap().expect("daemon");
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    });
}

#[cfg(target_os = "macos")]
fn wait_until(what: &str, mut is_met: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !is_met() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn adr0288_i1_i3_the_daemon_saves_the_slots_and_uses_them_after_a_start() {
    let dir = TempDir::new("daemon");
    let path = dir.0.join("config.toml");
    let send = ("in-1", "out-5");
    let remaining = config(&["in-1"], &["out-4", "out-5"], send);
    let saved = || std::fs::read_to_string(dir.0.join("virtual-slots.toml")).unwrap_or_default();
    let is_published = |id: &str| {
        ShmArena::open_existing_file(dir.arena())
            .is_ok_and(|arena| HalView(arena).slots().contains_key(id))
    };

    let all = config(&["in-1"], &["out-3", "out-4", "out-5"], send);
    voxid::fs::save_config(&path, &all).unwrap();
    let mut before = BTreeMap::new();
    with_daemon(&dir, || {
        wait_until("the slots are saved", || saved().contains("out-5"));
        before = HalView::open(&dir).slots();
        voxid::fs::save_config(&path, &remaining).unwrap();
        wait_until("the removal is saved", || saved().contains("released"));
        let hal = HalView::open(&dir);
        assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-5"]);
    });
    with_daemon(&dir, || {
        wait_until("out-5 is published", || is_published("out-5"));
        let hal = HalView::open(&dir);
        for id in ["out-4", "out-5"] {
            assert_eq!(hal.slots()[id], before[id], "{id}");
        }
        assert!(!hal.slots().contains_key("out-3"));
        assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-5"]);
    });
}
