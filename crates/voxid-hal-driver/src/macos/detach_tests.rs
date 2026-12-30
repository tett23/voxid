//! Tests of the detach order (docs/adr/0293-wait-for-audio-before-unmapping-shared-memory.md).
//!
//! They call the monitor steps themselves, so that no time passes and the order is fixed.

use super::*;
use core::cell::Cell;
use std::sync::mpsc::{Sender, channel};
use voxid::backend::{AudioBackend, AudioFormat, MacOsShmAudioBackend, VirtualDeviceSpec};

const IN_0: AudioObjectID = K_VOXID_INPUT_DEVICE_ID_BASE;
const OUT_0: AudioObjectID = K_VOXID_OUTPUT_DEVICE_ID_BASE;
const OUT_1: AudioObjectID = K_VOXID_OUTPUT_DEVICE_ID_BASE + 1;
const FRAMES: usize = 64;

std::thread_local! {
    static AFTER_LOAD: Cell<Option<&'static dyn Fn()>> = const { Cell::new(None) };
    static LOADS: Cell<usize> = const { Cell::new(0) };
    static UNMAPPED: Cell<usize> = const { Cell::new(0) };
}

/// Stop point of `do_io_operation`, just after it loads the mapping.
pub(super) fn after_arena_load() {
    LOADS.set(LOADS.get() + 1);
    if let Some(stop) = AFTER_LOAD.get() {
        stop();
    }
}

impl Drop for RetiredArena {
    fn drop(&mut self) {
        UNMAPPED.set(UNMAPPED.get() + 1);
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateFromUUIDBytes(alloc: *const c_void, bytes: CFUUIDBytes) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

/// A daemon on shared memory that only this test uses.
struct Daemon {
    name: String,
    backend: Option<MacOsShmAudioBackend>,
}

impl Daemon {
    fn start(test: &str) -> Self {
        let name = format!("/voxid-t293-{test}-{}", std::process::id());
        let _ = ShmArena::unlink(&name);
        let backend = Some(Self::open(&name));
        Self { name, backend }
    }

    fn open(name: &str) -> MacOsShmAudioBackend {
        let mut backend = MacOsShmAudioBackend::open_named(name).expect("open_named");
        for (id, direction) in [
            (0, DeviceDirection::Input),
            (1000, DeviceDirection::Output),
            (1001, DeviceDirection::Output),
        ] {
            backend
                .add_device(VirtualDeviceSpec {
                    id: DeviceId(id),
                    name: format!("ADR 0293 {id}"),
                    direction,
                    format: AudioFormat::stereo_48khz(128),
                    enabled: true,
                })
                .expect("add_device");
        }
        backend
    }

    /// Ends the daemon and removes the name.
    fn stop(&mut self) {
        self.backend = None;
        let _ = ShmArena::unlink(&self.name);
    }

    /// Ends the daemon and starts the next one on new shared memory.
    fn restart(&mut self) {
        self.stop();
        self.backend = Some(Self::open(&self.name));
    }

    fn arena(&self) -> &ShmArena {
        self.backend.as_ref().expect("running daemon").arena()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A driver without its monitor thread.
struct Driver(*mut c_void);

impl Driver {
    fn attached_to(daemon: &Daemon) -> Self {
        let uuid = unsafe {
            CFUUIDCreateFromUUIDBytes(
                core::ptr::null(),
                CFUUIDBytes::from_bytes(K_AUDIO_SERVER_PLUGIN_TYPE_UUID),
            )
        };
        let inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), uuid) };
        unsafe { CFRelease(uuid) };
        assert!(!inst.is_null());
        unsafe { set_monitored_shm_name(inst, &daemon.name) };
        let driver = Self(inst);
        driver.poll();
        assert!(!driver.published().is_null());
        UNMAPPED.set(0);
        driver
    }

    fn inst(&self) -> &VoxidHalDriverInstance {
        unsafe { &*self.0.cast::<VoxidHalDriverInstance>() }
    }

    fn poll(&self) {
        let _ = unsafe { poll_shm_names_once(self.0) };
    }

    fn published(&self) -> *mut ShmArenaLayout {
        self.inst().rt_shm_arena.load(Ordering::SeqCst)
    }

    fn retired(&self) -> usize {
        self.inst().non_rt.lock().unwrap().retired.len()
    }

    fn io(&self, device: AudioObjectID, value: f32) -> Vec<f32> {
        io(self.0, device, value)
    }

    /// Starts an audio operation on its own thread, and stops it just after the load.
    fn hold(&self, device: AudioObjectID) -> Held {
        let (loaded, has_loaded) = channel();
        let (resume, resumed) = channel::<()>();
        let inst = self.0 as usize;
        let thread = std::thread::spawn(move || {
            AFTER_LOAD.set(Some(Box::leak(Box::new(move || {
                loaded.send(()).expect("the test waits for the load");
                // A failed test must not touch the mapping, which may be gone.
                while resumed.recv().is_err() {
                    std::thread::park();
                }
            }))));
            io(inst as *mut c_void, device, 0.0)
        });
        has_loaded.recv().expect("the operation loads the mapping");
        Held { resume, thread }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = unsafe { release(self.0) };
    }
}

struct Held {
    resume: Sender<()>,
    thread: JoinHandle<Vec<f32>>,
}

impl Held {
    fn finish(self) -> Vec<f32> {
        self.resume.send(()).expect("held operation");
        self.thread.join().expect("held operation")
    }
}

fn io(inst: *mut c_void, device: AudioObjectID, value: f32) -> Vec<f32> {
    let mut samples = vec![value; FRAMES * CHANNELS as usize];
    let rc = unsafe {
        do_io_operation(
            inst,
            device,
            0,
            1,
            0,
            FRAMES as UInt32,
            core::ptr::null(),
            samples.as_mut_ptr().cast(),
            core::ptr::null_mut(),
        )
    };
    assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
    samples
}

#[test]
fn adr0293_i1_i3_a1_a2_reattach_keeps_mapping_until_held_operation_ends() {
    let mut daemon = Daemon::start("a1");
    let driver = Driver::attached_to(&daemon);
    let held = driver.hold(OUT_0);

    daemon.restart();
    driver.poll();
    assert_eq!(UNMAPPED.get(), 0, "unmapped while an operation uses it");
    assert_eq!(driver.retired(), 1);

    assert!(held.finish().iter().all(|&s| s == 0.0));
    driver.poll();
    assert_eq!((driver.retired(), UNMAPPED.get()), (0, 1));
}

#[test]
fn adr0293_i3_reattach_without_operations_unmaps_at_once() {
    let mut daemon = Daemon::start("idle");
    let driver = Driver::attached_to(&daemon);
    daemon.restart();
    driver.poll();
    assert_eq!((driver.retired(), UNMAPPED.get()), (0, 1));
}

#[test]
fn adr0293_i1_overlapping_operations_of_one_device_both_hold_the_mapping() {
    let mut daemon = Daemon::start("same");
    let driver = Driver::attached_to(&daemon);
    let (first, second) = (driver.hold(OUT_0), driver.hold(OUT_0));

    daemon.restart();
    driver.poll();
    first.finish();
    driver.poll();
    assert_eq!((driver.retired(), UNMAPPED.get()), (1, 0));
    second.finish();
    driver.poll();
    assert_eq!((driver.retired(), UNMAPPED.get()), (0, 1));
}

#[test]
fn adr0293_i3_slots_need_not_be_idle_at_the_same_time() {
    let mut daemon = Daemon::start("turns");
    let driver = Driver::attached_to(&daemon);
    let first = driver.hold(OUT_0);
    daemon.restart();
    driver.poll();

    let second = driver.hold(OUT_1);
    first.finish();
    driver.poll();
    assert_eq!((driver.retired(), UNMAPPED.get()), (0, 1));
    second.finish();
}

#[test]
fn adr0293_i2_i6_stuck_operation_delays_each_detach_by_20_polls_up_to_8_mappings() {
    let mut daemon = Daemon::start("limit");
    let driver = Driver::attached_to(&daemon);
    let stuck = driver.hold(OUT_0);

    for kept in 0..MAX_RETIRED_ARENAS {
        daemon.restart();
        if kept > 0 {
            for _ in 0..MAX_DETACH_WAIT_TICKS {
                driver.poll();
                assert_eq!(driver.retired(), kept);
            }
        }
        driver.poll();
        assert_eq!(driver.retired(), kept + 1);
        assert_eq!(UNMAPPED.get(), 0);
    }

    let current = driver.published();
    daemon.restart();
    for _ in 0..3 * MAX_DETACH_WAIT_TICKS {
        driver.poll();
        assert_eq!(driver.retired(), MAX_RETIRED_ARENAS);
        assert_eq!(driver.published(), current);
    }
    assert_eq!(UNMAPPED.get(), 0);

    stuck.finish();
    driver.poll();
    assert_eq!(
        (driver.retired(), UNMAPPED.get()),
        (0, MAX_RETIRED_ARENAS + 1)
    );
    let sent = vec![0.5; FRAMES * CHANNELS as usize];
    daemon
        .arena()
        .slot(SHM_ARENA_INPUT_SLOTS)
        .unwrap()
        .write_frames(&sent);
    assert_eq!(driver.io(OUT_0, 0.0), sent);
}

#[test]
fn adr0293_i4_i5_other_operations_use_new_mapping_without_the_lock() {
    let mut daemon = Daemon::start("new");
    let driver = Driver::attached_to(&daemon);
    let stuck = driver.hold(OUT_0);
    daemon.restart();
    driver.poll();
    assert_eq!(driver.retired(), 1);

    let sent = vec![0.25; FRAMES * CHANNELS as usize];
    for slot in [SHM_ARENA_INPUT_SLOTS, SHM_ARENA_INPUT_SLOTS + 1] {
        daemon.arena().slot(slot).unwrap().write_frames(&sent);
    }
    {
        let _lock = driver.inst().non_rt.lock().unwrap();
        assert_eq!(driver.io(OUT_0, 0.0), sent);
        assert_eq!(driver.io(OUT_1, 0.0), sent);
        driver.io(IN_0, 0.75);
    }
    let mut received = vec![0.0; sent.len()];
    daemon
        .arena()
        .slot(0)
        .unwrap()
        .read_frames_or_silence(&mut received);
    assert!(received.iter().all(|&s| s == 0.75));

    assert_eq!((driver.retired(), UNMAPPED.get()), (1, 0));
    stuck.finish();
}

#[test]
fn adr0293_i3_monitor_unmaps_every_tick_while_unattached() {
    let mut daemon = Daemon::start("tick");
    let driver = Driver::attached_to(&daemon);
    let held = driver.hold(OUT_0);
    daemon.stop();
    let mut unattached_ticks = 0;
    for _ in 0..2 {
        unsafe { monitor_tick(driver.0, &mut unattached_ticks) };
    }
    assert!(driver.published().is_null());
    assert_eq!((unattached_ticks, driver.retired()), (1, 1));

    held.finish();
    unsafe { monitor_tick(driver.0, &mut unattached_ticks) };
    assert_eq!((driver.retired(), UNMAPPED.get()), (0, 1));
}

#[test]
fn adr0293_i1_i2_attach_shm_monitor_waits_for_operations() {
    let daemon = Daemon::start("attach");
    let driver = Driver::attached_to(&daemon);
    let held = driver.hold(OUT_0);
    for kept in 1..=MAX_RETIRED_ARENAS {
        unsafe { attach_shm_monitor(driver.0, &daemon.name) }.expect("attach");
        assert_eq!((driver.retired(), UNMAPPED.get()), (kept, 0));
    }
    assert!(unsafe { attach_shm_monitor(driver.0, &daemon.name) }.is_err());
    assert_eq!((driver.retired(), UNMAPPED.get()), (MAX_RETIRED_ARENAS, 0));
    held.finish();
    unsafe { attach_shm_monitor(driver.0, &daemon.name) }.expect("attach");
    assert_eq!(driver.retired(), 0);
}

#[test]
fn adr0293_i1_device_without_slot_does_not_load_the_mapping() {
    let daemon = Daemon::start("noslot");
    let driver = Driver::attached_to(&daemon);
    let samples = driver.io(9_999, 1.0);
    assert_eq!(LOADS.get(), 0, "loaded the mapping");
    assert!(samples.iter().all(|&s| s == 0.0));
    let counts = &driver.inst().io_in_flight;
    assert!(counts.iter().all(|c| c.load(Ordering::SeqCst) == 0));
}

#[test]
fn adr0293_a1_stress_operations_survive_daemon_restarts() {
    let mut daemon = Daemon::start("stress");
    let driver = Driver::attached_to(&daemon);
    let stop = Arc::new(AtomicBool::new(false));
    let threads: Vec<_> = [OUT_0, OUT_0, OUT_1, IN_0]
        .into_iter()
        .map(|device| {
            let (inst, stop) = (driver.0 as usize, Arc::clone(&stop));
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    io(inst as *mut c_void, device, 0.1);
                }
            })
        })
        .collect();

    for _ in 0..60 {
        daemon.restart();
        for _ in 0..5 {
            driver.poll();
            assert!(driver.retired() <= MAX_RETIRED_ARENAS);
        }
    }
    stop.store(true, Ordering::Release);
    for thread in threads {
        thread.join().expect("audio thread");
    }
    driver.poll();
    assert_eq!(driver.retired(), 0);
}
