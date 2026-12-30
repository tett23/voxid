//! Each virtual device keeps one shared memory slot, for its name and for its sound
//! (docs/adr/0288-pin-virtual-device-shared-memory-slots.md).

#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use voxid::backend::{
    MacOsShmAudioBackend, SHM_ARENA_INPUT_SLOTS, SHM_ARENA_TOTAL_SLOTS, ShmArena, ShmSlotRegion,
};
use voxid::config::{
    InputDevice, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode, commit_config_on_runtime};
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
}

impl Daemon {
    fn start(dir: &Path, config: &VoxidConfig) -> Self {
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                .expect("runtime");
        let backend = MacOsShmAudioBackend::open_file(dir.join("shm")).expect("open_file");
        let arena = backend.shared_arena();
        runtime.attach_virtual_backend(Box::new(backend));
        assert_eq!(runtime.take_backend_warnings(), Vec::<String>::new());
        let mut driver = PlatformAudioIoDriver::new(FRAMES);
        driver.set_virtual_shm_arena(arena);
        let graph = runtime.take_graph().expect("graph");
        driver
            .start_with_config_recoverable(graph, runtime.config())
            .map_err(|(_, err)| err)
            .expect("start");
        assert!(driver.uses_timer_thread());
        Self { runtime, driver }
    }

    fn commit(&mut self, config: &VoxidConfig) {
        commit_config_on_runtime(&mut self.runtime, config.clone(), Some(&mut self.driver))
            .expect("commit");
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
            for (id, idx) in &outputs {
                let mut samples = [0.0_f32; FRAMES * 2];
                self.0
                    .slot(*idx)
                    .unwrap()
                    .read_frames_or_silence(&mut samples);
                if samples.iter().any(|s| s.abs() > HEARD) {
                    heard.insert(id.clone());
                }
            }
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
    let dir = TempDir::new("inputs");
    let mut daemon = Daemon::start(&dir.0, &config(&INPUTS, &["out-1"], ("in-2", "out-1")));
    let hal = HalView::open(&dir);
    daemon.commit(&config(&INPUTS[1..], &["out-1"], ("in-2", "out-1")));
    assert_eq!(hal.outputs_with_sound_from("in-2"), ["out-1"]);
    daemon.commit(&config(&INPUTS[1..], &["out-1"], ("in-3", "out-1")));
    assert_eq!(hal.outputs_with_sound_from("in-3"), ["out-1"]);
}

#[test]
fn adr0288_i1_i2_a_device_that_sorts_first_moves_no_other() {
    let before = ["out-2", "out-3", "out-9"];
    let after = ["out-10", "out-2", "out-3", "out-9"];
    let dir = TempDir::new("sorts-first");
    let mut daemon = Daemon::start(&dir.0, &config(&["in-1"], &before, ("in-1", "out-9")));
    let hal = HalView::open(&dir);
    let slots = hal.slots();
    daemon.commit(&config(&["in-1"], &after, ("in-1", "out-9")));
    for id in before {
        assert_eq!(hal.slots()[id], slots[id], "slot of {id}");
    }
    assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-9"]);
    daemon.commit(&config(&["in-1"], &after, ("in-1", "out-10")));
    assert_eq!(hal.outputs_with_sound_from("in-1"), ["out-10"]);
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
    let read_pos = output
        .header
        .read_pos
        .load(std::sync::atomic::Ordering::Acquire);

    daemon.commit(&both);
    assert_eq!(hal.slots(), slots);
    assert_eq!(
        output
            .header
            .read_pos
            .load(std::sync::atomic::Ordering::Acquire),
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
