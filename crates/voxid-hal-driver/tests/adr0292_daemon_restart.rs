//! The driver of today keeps its sound over a crash and a start of the daemon
//! (docs/adr/0292-keep-ring-positions-across-daemon-starts.md, `A2`).

#![cfg(target_os = "macos")]

use core::ffi::c_void;
use core::sync::atomic::Ordering;

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend,
    SHM_ARENA_INPUT_SLOTS, ShmArena, VirtualDeviceSpec,
};
use voxid_hal_driver::macos::{
    AudioObjectID, AudioServerPlugInDriverInterface, CFUUIDBytes, K_AUDIO_HARDWARE_NO_ERROR,
    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT, K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
    K_AUDIO_SERVER_PLUGIN_TYPE_UUID, K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE,
    UInt32, poll_shm_names_once, set_monitored_shm_name, voxid_hal_plugin_factory,
};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateFromUUIDBytes(alloc: *const c_void, bytes: CFUUIDBytes) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

const FRAMES: usize = 128;
const START: u64 = 1_000_000;

/// A driver in this process, without its monitor thread.
struct Driver(*mut c_void);

impl Driver {
    fn new(shm_name: &str) -> Self {
        let uuid = unsafe {
            CFUUIDCreateFromUUIDBytes(
                core::ptr::null(),
                CFUUIDBytes::from_bytes(K_AUDIO_SERVER_PLUGIN_TYPE_UUID),
            )
        };
        let inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), uuid) };
        unsafe { CFRelease(uuid) };
        assert!(!inst.is_null());
        unsafe { set_monitored_shm_name(inst, shm_name) };
        Self(inst)
    }

    fn vtable(&self) -> &'static AudioServerPlugInDriverInterface {
        unsafe {
            &*self
                .0
                .cast::<*const AudioServerPlugInDriverInterface>()
                .read()
        }
    }

    fn poll(&self) {
        let _ = unsafe { poll_shm_names_once(self.0) };
    }

    fn io(&self, device: AudioObjectID, operation: UInt32, samples: &mut [f32]) {
        let rc = unsafe {
            (self.vtable().do_io_operation)(
                self.0,
                device,
                0,
                1,
                operation,
                (samples.len() / 2) as UInt32,
                core::ptr::null(),
                samples.as_mut_ptr().cast(),
                core::ptr::null_mut(),
            )
        };
        assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = unsafe { (self.vtable().release)(self.0) };
    }
}

fn start_daemon(shm_name: &str) -> MacOsShmAudioBackend {
    let mut backend = MacOsShmAudioBackend::open_named(shm_name).expect("open_named");
    for (id, direction) in [(0, DeviceDirection::Input), (1000, DeviceDirection::Output)] {
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(id),
                name: format!("ADR 0292 {id}"),
                direction,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .expect("add_device");
    }
    backend
}

#[test]
fn adr0292_a2_unchanged_driver_passes_sound_after_a_crash_and_a_start() {
    let shm_name = format!("/voxid-t292-{}", std::process::id());
    let _ = ShmArena::unlink(&shm_name);
    let crashed = start_daemon(&shm_name);
    for idx in [0, SHM_ARENA_INPUT_SLOTS] {
        let header = &crashed.arena().slot(idx).unwrap().header;
        header.write_pos.store(START, Ordering::Release);
        header.read_pos.store(START, Ordering::Release);
    }
    let driver = Driver::new(&shm_name);
    driver.poll();
    let old = vec![0.9_f32; FRAMES * 2];
    let output = crashed.arena().slot(SHM_ARENA_INPUT_SLOTS).unwrap();
    output.write_frames(&old);
    driver.io(
        K_VOXID_INPUT_DEVICE_ID_BASE,
        K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
        &mut old.clone(),
    );
    core::mem::forget(crashed);

    let daemon = start_daemon(&shm_name);
    driver.poll();
    let output = daemon.arena().slot(SHM_ARENA_INPUT_SLOTS).unwrap();
    let input = daemon.arena().slot(0).unwrap();
    assert!(output.header.read_pos.load(Ordering::Acquire) >= START);
    assert!(input.header.write_pos.load(Ordering::Acquire) >= START);

    let mut heard = vec![1.0_f32; FRAMES * 2];
    driver.io(
        K_VOXID_OUTPUT_DEVICE_ID_BASE,
        K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
        &mut heard,
    );
    assert!(heard.iter().all(|&s| s == 0.0), "sound of the old daemon");

    let tone = vec![0.5_f32; FRAMES * 2];
    output.write_frames(&tone);
    driver.io(
        K_VOXID_OUTPUT_DEVICE_ID_BASE,
        K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
        &mut heard,
    );
    assert_eq!(heard, tone);
    driver.io(
        K_VOXID_INPUT_DEVICE_ID_BASE,
        K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
        &mut tone.clone(),
    );
    let mut received = vec![1.0_f32; FRAMES * 2];
    input.read_frames_or_silence(&mut received);
    assert_eq!(received, tone);

    drop(driver);
    drop(daemon);
    let _ = ShmArena::unlink(&shm_name);
}
