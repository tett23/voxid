//! The driver of today passes the sound of a virtual device that starts OFF and is switched ON
//! (docs/adr/0290-align-virtual-device-toggles-and-drop-stale-audio.md, `A1` and `A2`).

#![cfg(target_os = "macos")]

use core::ffi::c_void;
use std::time::{Duration, Instant};

use voxid::backend::{MacOsShmAudioBackend, ShmArena};
use voxid::config::{
    InputDevice, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode, VirtualSlotTable, commit_config_on_runtime};
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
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

/// One virtual input, which plays into one virtual output.
fn config(is_on: bool) -> VoxidConfig {
    let mut config = VoxidConfig::default();
    config.audio.buffer_frames = FRAMES as u32;
    let mut input = InputDevice::new("in", "in");
    input.source_kind = InputSourceKind::Virtual;
    input.enabled = is_on;
    config.inputs = vec![input];
    let mut output = OutputDevice::new("out", "out");
    output.target_kind = OutputTargetKind::Virtual;
    output.enabled = is_on;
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

/// Plays into the virtual input and listens to the virtual output, as applications do.
fn is_heard(driver: &Driver, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        driver.io(
            K_VOXID_INPUT_DEVICE_ID_BASE,
            K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
            &mut [0.5; FRAMES * 2],
        );
        std::thread::sleep(Duration::from_millis(2));
        let mut samples = [0.0; FRAMES * 2];
        driver.io(
            K_VOXID_OUTPUT_DEVICE_ID_BASE,
            K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
            &mut samples,
        );
        if samples.iter().any(|sample| sample.abs() > 0.1) {
            return true;
        }
    }
    false
}

#[test]
fn adr0290_a1_a2_unchanged_driver_passes_sound_after_the_switch() {
    let shm_name = format!("/voxid-adr0290-{}", std::process::id());
    let _ = ShmArena::unlink(&shm_name);
    let mut runtime =
        AudioEngineRuntime::new_in_process(config(false), RuntimeMode::HeadlessDaemon)
            .expect("runtime");
    let backend = MacOsShmAudioBackend::open_named(&shm_name)
        .expect("open_named")
        .with_slots_from_device_ids();
    let arena = backend.shared_arena();
    runtime.attach_virtual_backend_with_slots(Box::new(backend), VirtualSlotTable::default());
    let mut io = PlatformAudioIoDriver::new(FRAMES);
    io.set_virtual_shm_arena(arena);
    io.set_virtual_slots(runtime.virtual_slot_map());
    let graph = runtime.take_graph().expect("graph");
    io.start_with_config_recoverable(graph, runtime.config())
        .map_err(|(_, err)| err)
        .expect("start");
    let driver = Driver::new(&shm_name);
    driver.poll();
    assert!(!is_heard(&driver, Duration::from_millis(100)));

    commit_config_on_runtime(&mut runtime, config(true), Some(&mut io)).expect("commit");
    driver.poll();
    assert!(is_heard(&driver, Duration::from_secs(5)));

    let _ = io.stop();
    drop(driver);
    let _ = ShmArena::unlink(&shm_name);
}
