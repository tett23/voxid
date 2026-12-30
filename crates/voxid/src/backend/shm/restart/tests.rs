//! Tests of docs/adr/0292-keep-ring-positions-across-daemon-starts.md on files that only one test
//! uses. The driver is played by its ring operations, which are split into load, copy, and store.

use super::*;
use crate::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend, VirtualDeviceSpec,
};
use std::path::PathBuf;

const INPUT: usize = 0;
const OUTPUT: usize = SHM_ARENA_INPUT_SLOTS;
const START: u64 = 1_000_000;
const FRAMES: usize = 128;
const OLD: u32 = 1;
const NEW: u32 = 2;
const PEER_ALIVE: usize = core::mem::offset_of!(ShmArenaHeader, peer_alive);

struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vx292-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn arena(&self) -> PathBuf {
        self.0.join("shm")
    }

    /// Starts the daemon `pid`. `running` are the names of the running processes.
    fn start(
        &self,
        pid: u32,
        running: &[(u32, &str)],
    ) -> Result<MacOsShmAudioBackend, AudioBackendError> {
        let name_of = |pid| {
            let (_, name) = running.iter().find(|(running, _)| *running == pid)?;
            Some((*name).to_string())
        };
        open(&Place::File(&self.arena()), pid, &name_of)
            .map(|arena| MacOsShmAudioBackend::with_arena(arena, pid))
    }

    fn start_alone(&self, pid: u32) -> MacOsShmAudioBackend {
        self.start(pid, &[(pid, "voxid")]).expect("start")
    }

    /// The view of the driver, which stays on the memory that it opened.
    fn driver(&self) -> ShmArena {
        ShmArena::open_existing_file(self.arena()).expect("driver")
    }

    /// The daemon `OLD` ran for a while with one device in each direction, and then crashed.
    fn crashed(&self) -> ShmArena {
        let mut backend = self.start_alone(OLD);
        add_devices(&mut backend);
        for idx in 0..SHM_ARENA_TOTAL_SLOTS {
            set_positions(backend.arena(), idx, START, START);
        }
        crash(backend);
        self.driver()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn crash(backend: MacOsShmAudioBackend) {
    core::mem::forget(backend);
}

fn device(direction: DeviceDirection, id: u32) -> VirtualDeviceSpec {
    VirtualDeviceSpec {
        id: DeviceId(id),
        name: format!("ADR 0292 {id}"),
        direction,
        format: AudioFormat::stereo_48khz(128),
        enabled: true,
    }
}

fn add_devices(backend: &mut MacOsShmAudioBackend) {
    for spec in [
        device(DeviceDirection::Input, 0),
        device(DeviceDirection::Output, 1000),
    ] {
        backend.add_device(spec).expect("add_device");
    }
}

fn set_positions(arena: &ShmArena, idx: usize, write_pos: u64, read_pos: u64) {
    let header = &arena.slot(idx).unwrap().header;
    header.write_pos.store(write_pos, Ordering::Release);
    header.read_pos.store(read_pos, Ordering::Release);
}

fn positions(arena: &ShmArena, idx: usize) -> (u64, u64) {
    let header = &arena.slot(idx).unwrap().header;
    (
        header.write_pos.load(Ordering::Acquire),
        header.read_pos.load(Ordering::Acquire),
    )
}

fn assert_in_range(arena: &ShmArena) {
    for idx in 0..SHM_ARENA_TOTAL_SLOTS {
        let (write_pos, read_pos) = positions(arena, idx);
        assert!(
            write_pos >= read_pos && write_pos - read_pos <= SHM_SLOT_FRAMES as u64,
            "slot {idx}: write_pos={write_pos} read_pos={read_pos}"
        );
    }
}

fn tone(value: f32) -> Vec<f32> {
    vec![value; FRAMES * usize::from(CHANNELS)]
}

fn read(arena: &ShmArena, idx: usize) -> Vec<f32> {
    let mut out = tone(-1.0);
    arena.slot(idx).unwrap().read_frames_or_silence(&mut out);
    out
}

/// Whether `value` gets through the ring within 1 s of blocks.
fn passes(from: &ShmArena, to: &ShmArena, idx: usize, value: f32) -> bool {
    (0..48_000 / FRAMES).any(|_| {
        from.slot(idx).unwrap().write_frames(&tone(value));
        read(to, idx).contains(&value)
    })
}

/// One operation of the driver on `idx`: it reads an output and writes an input.
struct DriverOperation {
    idx: usize,
    own: u64,
    frames: usize,
}

impl DriverOperation {
    fn load(arena: &ShmArena, idx: usize) -> Self {
        let (write_pos, read_pos) = positions(arena, idx);
        let unread = write_pos.saturating_sub(read_pos) as usize;
        let (own, frames) = if idx == OUTPUT {
            (read_pos, unread)
        } else {
            (write_pos, SHM_SLOT_FRAMES.saturating_sub(unread))
        };
        Self {
            idx,
            own,
            frames: frames.min(FRAMES),
        }
    }

    fn copy(&self, arena: &ShmArena) {
        if self.idx == INPUT {
            for i in 0..self.frames * 2 {
                let sample = (self.own as usize % SHM_SLOT_FRAMES * 2 + i) % (SHM_SLOT_FRAMES * 2);
                arena.slot(self.idx).unwrap().samples_bits[sample]
                    .store(0.125_f32.to_bits(), Ordering::Relaxed);
            }
        }
    }

    fn store(&self, arena: &ShmArena) {
        let header = &arena.slot(self.idx).unwrap().header;
        let own = if self.idx == OUTPUT {
            &header.read_pos
        } else {
            &header.write_pos
        };
        own.store(self.own + self.frames as u64, Ordering::Release);
    }
}

fn assert_sound_passes(daemon: &MacOsShmAudioBackend, driver: &ShmArena) {
    assert_in_range(daemon.arena());
    assert!(passes(daemon.arena(), driver, OUTPUT, 0.5), "output");
    assert!(passes(driver, daemon.arena(), INPUT, 0.25), "input");
}

#[test]
fn adr0292_i1_i2_a1_driver_operation_over_a_start_keeps_the_sound() {
    for idx in [OUTPUT, INPUT] {
        let dir = Dir::new(&format!("over-{idx}"));
        let driver = dir.crashed();
        let operation = DriverOperation::load(&driver, idx);
        operation.copy(&driver);
        let mut daemon = dir.start_alone(NEW);
        operation.store(&driver);
        add_devices(&mut daemon);
        assert_sound_passes(&daemon, &driver);
        assert!(positions(&driver, idx).0 >= START);
    }
}

#[test]
fn adr0292_i1_i2_a1_driver_operation_may_interleave_with_every_step() {
    let ends = 0..=TAKE_OVER.len();
    for idx in [OUTPUT, INPUT] {
        let dir = Dir::new(&format!("steps-{idx}"));
        for (load, copy, store) in ends
            .clone()
            .flat_map(|a| ends.clone().map(move |b| (a, b)))
            .flat_map(|(a, b)| ends.clone().map(move |c| (a, b, c)))
            .filter(|(a, b, c)| a <= b && b <= c)
        {
            let _ = std::fs::remove_file(dir.arena());
            let driver = dir.crashed();
            driver.slot(OUTPUT).unwrap().write_frames(&tone(0.9));
            driver.slot(INPUT).unwrap().write_frames(&tone(0.8));
            let driver_owned = |arena| (positions(arena, OUTPUT).1, positions(arena, INPUT).0);

            let mut arena = dir.driver();
            let mut operation = None;
            for at in ends.clone() {
                if at == load {
                    operation = Some(DriverOperation::load(&driver, idx));
                }
                let operation = operation.as_ref();
                if at == copy {
                    operation.unwrap().copy(&driver);
                }
                if at == store {
                    operation.unwrap().store(&driver);
                }
                if let Some(step) = TAKE_OVER.get(at) {
                    let before = driver_owned(&driver);
                    step(&mut arena, NEW);
                    assert_eq!(driver_owned(&driver), before);
                }
                assert_in_range(&driver);
            }
            let daemon = MacOsShmAudioBackend::with_arena(arena, NEW);
            assert_sound_passes(&daemon, &driver);
        }
    }
}

#[test]
fn adr0292_i3_no_sound_from_before_the_start() {
    for exits_normally in [false, true] {
        let dir = Dir::new(&format!("old-{exits_normally}"));
        let driver = dir.crashed();
        if exits_normally {
            drop(MacOsShmAudioBackend::with_arena(dir.driver(), OLD));
            assert!(!driver.header().peer_alive.load(Ordering::Acquire));
        }
        for (idx, value) in [(OUTPUT, 0.9), (INPUT, 0.8)] {
            // Across the end of the ring.
            let near_end = START - START % SHM_SLOT_FRAMES as u64 + SHM_SLOT_FRAMES as u64 - 5;
            set_positions(&driver, idx, near_end, near_end);
            let slot = driver.slot(idx).unwrap();
            slot.write_frames(&tone(value));
            slot.header.xrun_count.store(7, Ordering::Release);
        }
        let unread = positions(&driver, OUTPUT);

        let daemon = dir.start_alone(NEW);
        assert_eq!(positions(&driver, OUTPUT), unread);
        let (write_pos, read_pos) = positions(&driver, INPUT);
        assert_eq!(write_pos, read_pos);
        for idx in [OUTPUT, INPUT] {
            let xruns = &driver.slot(idx).unwrap().header.xrun_count;
            assert_eq!(xruns.load(Ordering::Acquire), 7);
        }
        assert_eq!(read(&driver, OUTPUT), tone(0.0));
        assert_eq!(read(daemon.arena(), INPUT), tone(0.0));
        let header = driver.header();
        assert_eq!(header.engine_pid.load(Ordering::Acquire), NEW);
        assert!(header.peer_alive.load(Ordering::Acquire));
        let (_, present, ..) = driver
            .device_name_slot(OUTPUT)
            .unwrap()
            .read_device_meta()
            .unwrap_or((0, false, false, String::new()));
        assert!(!present, "the device waits until the new daemon adds it");
    }
}

#[test]
fn adr0292_i1_unread_frames_at_the_limits_decide_the_reuse() {
    let cap = SHM_SLOT_FRAMES as u64;
    for (idx, write_pos, is_kept) in [
        (OUTPUT, START, true),
        (OUTPUT, START + cap, true),
        (OUTPUT, START + cap + 1, false),
        (OUTPUT, START - 1, false),
        (OUTPUT, 0, false),
        (SHM_ARENA_TOTAL_SLOTS - 1, 0, false),
        (INPUT, START + cap + 1, true),
        (INPUT, 0, true),
    ] {
        let dir = Dir::new("limits");
        let old = dir.crashed();
        set_positions(&old, idx, write_pos, START);
        let mut daemon = dir.start_alone(NEW);
        add_devices(&mut daemon);
        let is_same = old.header().engine_pid.load(Ordering::Acquire) == NEW;
        assert_eq!(is_same, is_kept, "slot {idx} write_pos={write_pos}");
        assert_sound_passes(&daemon, &dir.driver());
    }
}

fn bytes(arena: &ShmArena) -> Vec<u8> {
    // SAFETY: nothing writes to the arena during the copy, and every byte of it is initialized.
    unsafe {
        core::slice::from_raw_parts(
            arena.as_layout_ptr().cast::<u8>(),
            size_of::<ShmArenaLayout>(),
        )
    }
    .to_vec()
}

type Damage = fn(&mut ShmArena);

/// Arenas that this version cannot use, and whether their `magic` is valid.
const UNUSABLE: [(&str, bool, Damage); 5] = [
    ("version", true, |arena| {
        arena.header_mut().protocol_version = SHM_PROTOCOL_VERSION - 1;
    }),
    ("magic", false, |arena| arena.header_mut().magic = 0),
    ("slot", true, |arena| {
        // The start ended before it wrote the last slot.
        let last = arena.as_layout_ptr().cast_mut();
        // SAFETY: nothing else uses the arena of this test.
        unsafe { (*last).slots[SHM_ARENA_TOTAL_SLOTS - 1].header.magic = 0 };
    }),
    ("negative", true, |arena| {
        set_positions(arena, OUTPUT, 0, START);
    }),
    ("too many", true, |arena| {
        set_positions(arena, OUTPUT, START + 8193, START);
    }),
];

#[test]
fn adr0292_i4_replaced_arena_only_loses_peer_alive() {
    for (label, has_magic, damage) in UNUSABLE {
        let dir = Dir::new("replace");
        let mut old = dir.crashed();
        damage(&mut old);
        let mut expected = bytes(&old);
        expected[PEER_ALIVE] = u8::from(!has_magic);

        let mut daemon = dir.start_alone(NEW);
        add_devices(&mut daemon);
        let driver = dir.driver();
        assert!(
            driver.header().peer_alive.load(Ordering::Acquire),
            "{label}"
        );
        assert_sound_passes(&daemon, &driver);
        drop(daemon);
        assert!(bytes(&old) == expected, "{label}: the old arena changed");
    }
}

#[test]
fn adr0292_i4_too_small_or_open_files_are_replaced() {
    use std::os::unix::fs::PermissionsExt;

    for len in [0, 8, 4096] {
        let dir = Dir::new("small");
        drop(dir.crashed());
        let old = File::options()
            .read(true)
            .write(true)
            .open(dir.arena())
            .unwrap();
        old.set_len(len).unwrap();
        let daemon = dir.start_alone(NEW);
        assert_eq!(old.metadata().unwrap().len(), len);
        if len == 4096 {
            let header = MappedHeader::new(&old).unwrap();
            assert!(!header.get().peer_alive.load(Ordering::Acquire));
        }
        assert_sound_passes(&daemon, &dir.driver());
    }

    let dir = Dir::new("mode");
    let old = dir.crashed();
    std::fs::set_permissions(dir.arena(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let _daemon = dir.start_alone(NEW);
    assert!(!old.header().peer_alive.load(Ordering::Acquire));
    let mode = std::fs::metadata(dir.arena()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn adr0292_i4_foreign_arena_is_refused_and_kept() {
    assert!(check_uid(501, 501, "shm").is_ok());
    assert!(matches!(
        check_uid(0, 501, "shm"),
        Err(AudioBackendError::PermissionDenied(_))
    ));

    let dir = Dir::new("link");
    let target = dir.0.join("target");
    std::fs::write(&target, b"kept").unwrap();
    std::os::unix::fs::symlink(&target, dir.arena()).unwrap();
    assert!(dir.start(NEW, &[(NEW, "voxid")]).is_err());
    assert!(dir.arena().is_symlink());
    assert_eq!(std::fs::read(&target).unwrap(), b"kept");
}

#[test]
fn adr0292_i5_start_that_ends_after_any_step_is_done_again() {
    for done in 0..=TAKE_OVER.len() {
        let dir = Dir::new("again");
        let driver = dir.crashed();
        driver.slot(OUTPUT).unwrap().write_frames(&tone(0.9));
        driver.slot(INPUT).unwrap().write_frames(&tone(0.8));
        let mut arena = dir.driver();
        for step in &TAKE_OVER[..done] {
            step(&mut arena, OLD);
        }

        let mut daemon = dir.start_alone(NEW);
        add_devices(&mut daemon);
        assert_eq!(read(&driver, OUTPUT), tone(0.0));
        assert_eq!(read(daemon.arena(), INPUT), tone(0.0));
        assert_sound_passes(&daemon, &driver);
    }
}

#[test]
fn adr0292_i5_replacement_that_ends_after_any_step_is_done_again() {
    let after: [fn(&Dir, &ShmArena); 4] = [
        |_, old| old.header().peer_alive.store(false, Ordering::Release),
        |dir, _| std::fs::remove_file(dir.arena()).unwrap(),
        |dir, _| {
            std::fs::remove_file(dir.arena()).unwrap();
            drop(ShmArena::create_or_open_file(dir.arena()).unwrap());
        },
        |dir, _| {
            std::fs::remove_file(dir.arena()).unwrap();
            let mut arena = ShmArena::create_or_open_file(dir.arena()).unwrap();
            arena.header_mut().magic = SHM_ARENA_MAGIC;
            arena.header_mut().protocol_version = SHM_PROTOCOL_VERSION;
        },
    ];
    for step in after {
        let dir = Dir::new("replace-again");
        let old = dir.crashed();
        set_positions(&old, OUTPUT, 0, START);
        step(&dir, &old);
        let mut daemon = dir.start_alone(NEW);
        add_devices(&mut daemon);
        assert_sound_passes(&daemon, &dir.driver());
    }
}

#[test]
fn adr0292_i6_living_owner_keeps_positions_samples_and_devices() {
    let dir = Dir::new("living");
    let driver = dir.crashed();
    driver.slot(INPUT).unwrap().write_frames(&tone(0.8));
    // The two positions of a running ring may look like a negative number of unread frames.
    set_positions(&driver, OUTPUT, START, START + 1);
    let before = bytes(&driver);

    let running = [(OLD, "voxid"), (NEW, "voxid")];
    let second = dir.start(NEW, &running).expect("shared");
    assert!(bytes(&driver) == before, "the start changed the arena");
    drop(second);
    assert!(bytes(&driver) == before, "the end changed the arena");

    let mut second = dir.start(NEW, &running).expect("shared");
    second
        .add_device(device(DeviceDirection::Input, 0))
        .expect("add_device");
    drop(second);
    assert!(driver.header().peer_alive.load(Ordering::Acquire));
    assert_eq!(driver.header().engine_pid.load(Ordering::Acquire), OLD);
    let output = driver.device_name_slot(OUTPUT).unwrap();
    assert!(
        output
            .read_device_meta()
            .is_some_and(|(_, present, ..)| present)
    );
    let slot = &driver.slot(OUTPUT).unwrap().header;
    assert!(slot.active.load(Ordering::Acquire));
    assert_eq!(positions(&driver, OUTPUT), (START, START + 1));
    assert_eq!(positions(&driver, INPUT), (START + FRAMES as u64, START));
}

#[test]
fn adr0292_i6_unusable_arena_of_a_living_owner_is_refused_and_kept() {
    for (label, _, damage) in &UNUSABLE[..1] {
        let dir = Dir::new("living-other");
        let mut driver = dir.crashed();
        damage(&mut driver);
        let before = bytes(&driver);
        let running = [(OLD, "voxid"), (NEW, "voxid")];
        assert!(dir.start(NEW, &running).is_err(), "{label}");
        assert!(bytes(&driver) == before, "{label}");
        assert!(bytes(&dir.driver()) == before, "{label}");
    }
}

#[test]
fn adr0292_i1_i3_ended_owner_or_reused_pid_is_taken_over() {
    for running in [
        vec![(NEW, "voxid")],
        vec![(OLD, "other"), (NEW, "voxid")],
        vec![],
    ] {
        let dir = Dir::new("ended");
        let driver = dir.crashed();
        driver.slot(OUTPUT).unwrap().write_frames(&tone(0.9));
        let daemon = dir.start(NEW, &running).expect("start");
        assert_eq!(driver.header().engine_pid.load(Ordering::Acquire), NEW);
        assert_eq!(read(&driver, OUTPUT), tone(0.0));
        assert_sound_passes(&daemon, &driver);
        drop(daemon);
        assert!(!driver.header().peer_alive.load(Ordering::Acquire));
    }
}

#[test]
fn adr0292_i6_name_of_own_process_finds_only_running_processes() {
    let own = name_of_own_process(std::process::id());
    if cfg!(feature = "ipc") {
        assert!(own.is_some_and(|name| !name.is_empty()));
    }
    let mut child = std::process::Command::new("true").spawn().unwrap();
    child.wait().unwrap();
    assert_eq!(name_of_own_process(child.id()), None);
}

#[test]
fn adr0292_i1_i2_named_arena_keeps_its_positions() {
    let name = format!("/vx292-{}", std::process::id());
    let _ = ShmArena::unlink(&name);
    let start = |pid| {
        let arena = open(&Place::Named(&name), pid, &|_| None).expect("start");
        MacOsShmAudioBackend::with_arena(arena, pid)
    };
    let mut old = start(OLD);
    add_devices(&mut old);
    set_positions(old.arena(), OUTPUT, START, START);
    let driver = ShmArena::open_existing(&name).expect("driver");
    crash(old);

    let daemon = start(NEW);
    assert_eq!(positions(&driver, OUTPUT), (START, START));
    assert_sound_passes(&daemon, &driver);
    crash(daemon);

    set_positions(&driver, OUTPUT, 0, START);
    let daemon = start(OLD);
    assert!(!driver.header().peer_alive.load(Ordering::Acquire));
    assert_eq!(positions(daemon.arena(), OUTPUT), (0, 0));
    drop(daemon);
    let _ = ShmArena::unlink(&name);
}

#[test]
fn adr0292_i6_arena_made_after_the_look_is_not_initialized_again() {
    let dir = Dir::new("made");
    let driver = dir.crashed();
    let before = bytes(&driver);
    let path = dir.arena();
    assert!(Place::File(&path).create(NEW).expect("create").is_none());
    assert!(
        bytes(&driver) == before,
        "the arena of the other daemon changed"
    );
}

#[test]
fn adr0288_i5_device_id_is_the_slot_or_an_error() {
    let dir = Dir::new("pinned");
    let mut daemon = dir.start_alone(OLD).with_slots_from_device_ids();
    for (direction, id) in [
        (DeviceDirection::Input, 32),
        (DeviceDirection::Output, 31),
        (DeviceDirection::Output, 64),
    ] {
        assert!(daemon.add_device(device(direction, id)).is_err(), "{id}");
    }
    daemon
        .add_device(device(DeviceDirection::Input, 5))
        .unwrap();
    daemon
        .add_device(device(DeviceDirection::Output, 40))
        .unwrap();
    assert!(
        daemon
            .add_device(device(DeviceDirection::Output, 40))
            .is_err()
    );
    let published: Vec<usize> = (0..SHM_ARENA_TOTAL_SLOTS)
        .filter(|idx| is_present(daemon.arena(), *idx))
        .collect();
    assert_eq!(published, [5, 40]);
}

#[test]
fn adr0288_i6_a_full_ring_is_silent_for_the_next_device() {
    let dir = Dir::new("full");
    let mut daemon = dir.start_alone(OLD).with_slots_from_device_ids();
    let slot = daemon.shared_arena();
    let slot = slot.slot(OUTPUT).unwrap();
    set_positions(daemon.arena(), OUTPUT, START, START);
    slot.write_frames(&vec![0.9; SHM_SLOT_FRAMES * usize::from(CHANNELS)]);
    daemon
        .add_device(device(DeviceDirection::Output, OUTPUT as u32))
        .unwrap();
    assert_eq!(
        positions(daemon.arena(), OUTPUT),
        (START + SHM_SLOT_FRAMES as u64, START)
    );
    let mut heard = vec![1.0; SHM_SLOT_FRAMES * usize::from(CHANNELS)];
    slot.read_frames_or_silence(&mut heard);
    assert!(heard.iter().all(|sample| *sample == 0.0));
}

/// Two daemons with different runtime directories share the arena (root ADR 0292).
#[test]
fn adr0288_i1_i7_second_daemon_leaves_the_devices_of_the_first_alone() {
    let dir = Dir::new("second");
    let mut first = dir.start_alone(OLD).with_slots_from_device_ids();
    first.add_device(device(DeviceDirection::Input, 0)).unwrap();
    first.set_device_enabled(DeviceId(0), false).unwrap();
    first.arena().slot(1).unwrap().write_frames(&tone(0.7));
    let before = bytes(first.arena());

    let running = [(OLD, "voxid"), (NEW, "voxid")];
    let start = || {
        let second = dir.start(NEW, &running).expect("shared");
        second.with_slots_from_device_ids()
    };
    let mut second = start();
    assert!(
        second
            .add_device(device(DeviceDirection::Input, 0))
            .is_err()
    );
    assert!(
        bytes(first.arena()) == before,
        "a refused device changed the arena"
    );
    drop(second);
    assert!(bytes(first.arena()) == before, "the end changed the arena");

    // It can use the other slots, again after each end, and does not touch their sound.
    for _ in 0..2 {
        let mut second = start();
        second
            .add_device(device(DeviceDirection::Input, 1))
            .unwrap();
        assert!(is_present(first.arena(), 1));
        assert_eq!(positions(first.arena(), 1), (FRAMES as u64, 0));
        assert!(first.add_device(device(DeviceDirection::Input, 1)).is_err());
        drop(second);
        assert!(!is_present(first.arena(), 1));
        assert!(is_present(first.arena(), 0));
    }
}

fn is_present(arena: &ShmArena, idx: usize) -> bool {
    let name = arena.device_name_slot(idx).unwrap();
    name.read_device_meta()
        .is_some_and(|(_, present, ..)| present)
}
