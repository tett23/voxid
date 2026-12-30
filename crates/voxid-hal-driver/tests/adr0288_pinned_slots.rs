//! The driver of today gives each virtual output one UID and its own sound, over a removal and a
//! start of the daemon (docs/adr/0288-pin-virtual-device-shared-memory-slots.md, `A2` and `A3`).

#![cfg(target_os = "macos")]

use core::ffi::c_void;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use voxid::backend::{MacOsShmAudioBackend, SHM_ARENA_OUTPUT_SLOTS, ShmArena};
use voxid::config::{
    InputDevice, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::engine::virtual_slots::ParsedSlots;
use voxid::engine::{AudioEngineRuntime, RuntimeMode, VirtualSlotTable, commit_config_on_runtime};
use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};
use voxid_hal_driver::macos::{
    AudioObjectID, AudioObjectPropertyAddress, AudioServerPlugInDriverInterface, CFUUIDBytes,
    K_AUDIO_DEVICE_PROPERTY_DEVICE_UID, K_AUDIO_HARDWARE_NO_ERROR,
    K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN, K_AUDIO_OBJECT_PROPERTY_NAME,
    K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL, K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX, K_AUDIO_SERVER_PLUGIN_TYPE_UUID,
    K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE, UInt32, poll_shm_names_once,
    set_monitored_shm_name, voxid_hal_plugin_factory,
};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateFromUUIDBytes(alloc: *const c_void, bytes: CFUUIDBytes) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut i8,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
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

    /// `kAudioDevicePropertyDeviceUID` of the virtual outputs, by name.
    fn uids(&self) -> BTreeMap<String, String> {
        let objects = K_VOXID_OUTPUT_DEVICE_ID_BASE
            ..K_VOXID_OUTPUT_DEVICE_ID_BASE + SHM_ARENA_OUTPUT_SLOTS as AudioObjectID;
        objects
            .filter_map(|object| {
                let name = self.string(object, K_AUDIO_OBJECT_PROPERTY_NAME)?;
                Some((
                    name,
                    self.string(object, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID)?,
                ))
            })
            .collect()
    }

    /// `None` when there is no such device.
    fn string(&self, object: AudioObjectID, selector: UInt32) -> Option<String> {
        let address = AudioObjectPropertyAddress {
            selector,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut value: *const c_void = core::ptr::null();
        let mut size = 0;
        let rc = unsafe {
            (self.vtable().get_property_data)(
                self.0,
                object,
                0,
                &address,
                0,
                core::ptr::null(),
                size_of::<*const c_void>() as UInt32,
                &mut size,
                (&raw mut value).cast(),
            )
        };
        if rc != K_AUDIO_HARDWARE_NO_ERROR || value.is_null() {
            return None;
        }
        let mut buffer = [0_i8; 256];
        let is_copied = unsafe { CFStringGetCString(value, buffer.as_mut_ptr(), 256, 0x0800_0100) };
        unsafe { CFRelease(value) };
        assert!(is_copied);
        let text = unsafe { core::ffi::CStr::from_ptr(buffer.as_ptr()) };
        Some(text.to_str().unwrap().to_string())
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

/// One virtual input, which plays into the output `target`.
fn config(outputs: &[&str], target: &str) -> VoxidConfig {
    let mut config = VoxidConfig::default();
    config.audio.buffer_frames = FRAMES as u32;
    let mut input = InputDevice::new("in-1", "source");
    input.source_kind = InputSourceKind::Virtual;
    config.inputs = vec![input];
    config.outputs = outputs
        .iter()
        .map(|id| {
            let mut output = OutputDevice::new(*id, *id);
            output.target_kind = OutputTargetKind::Virtual;
            output
        })
        .collect();
    config.sends = vec![MixerSend {
        input_id: "in-1".to_string(),
        output_id: target.to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    }];
    config
}

struct Daemon {
    runtime: AudioEngineRuntime,
    io: PlatformAudioIoDriver,
}

impl Daemon {
    fn start(shm_name: &str, slots: VirtualSlotTable, config: &VoxidConfig) -> Self {
        let mut runtime =
            AudioEngineRuntime::new_in_process(config.clone(), RuntimeMode::HeadlessDaemon)
                .expect("runtime");
        let backend = MacOsShmAudioBackend::open_named(shm_name)
            .expect("open_named")
            .with_slots_from_device_ids();
        let arena = backend.shared_arena();
        runtime.attach_virtual_backend_with_slots(Box::new(backend), slots);
        let mut io = PlatformAudioIoDriver::new(FRAMES);
        io.set_virtual_shm_arena(arena);
        io.set_virtual_slots(runtime.virtual_slot_map());
        let graph = runtime.take_graph().expect("graph");
        io.start_with_config_recoverable(graph, runtime.config())
            .map_err(|(_, err)| err)
            .expect("start");
        Self { runtime, io }
    }

    fn commit(&mut self, config: &VoxidConfig) {
        commit_config_on_runtime(&mut self.runtime, config.clone(), Some(&mut self.io))
            .expect("commit");
    }

    fn end(mut self) {
        let _ = self.io.stop();
    }
}

/// Plays into the virtual input as an application does, and returns the UIDs of the outputs with
/// sound.
fn uids_with_sound(driver: &Driver) -> BTreeSet<String> {
    let mut heard = BTreeSet::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut rounds_after_sound = 0;
    while rounds_after_sound < 20 && Instant::now() < deadline {
        driver.io(
            K_VOXID_INPUT_DEVICE_ID_BASE,
            K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
            &mut [0.5; FRAMES * 2],
        );
        std::thread::sleep(Duration::from_millis(2));
        for uid in driver.uids().into_values() {
            let slot: AudioObjectID = uid.rsplit('-').next().unwrap().parse().unwrap();
            let mut samples = [0.0; FRAMES * 2];
            driver.io(
                K_VOXID_OUTPUT_DEVICE_ID_BASE + slot,
                K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                &mut samples,
            );
            if samples.iter().any(|s| s.abs() > 1e-3) {
                heard.insert(uid);
            }
        }
        rounds_after_sound += usize::from(!heard.is_empty());
    }
    heard
}

#[test]
fn adr0288_a2_a3_unchanged_driver_keeps_the_uid_and_the_sound_of_each_output() {
    let remaining = ["out-4", "out-5"];
    for target in remaining {
        let shm_name = format!("/voxid-adr0288-{}", std::process::id());
        let _ = ShmArena::unlink(&shm_name);
        let all = config(&["out-3", "out-4", "out-5"], target);
        let mut daemon = Daemon::start(&shm_name, VirtualSlotTable::default(), &all);
        let driver = Driver::new(&shm_name);
        driver.poll();
        let before = driver.uids();
        assert_eq!(before.len(), 3);
        let expected: BTreeMap<String, String> = remaining
            .iter()
            .map(|id| ((*id).to_string(), before[*id].clone()))
            .collect();
        let sound = BTreeSet::from([expected[target].clone()]);

        let config = config(&remaining, target);
        daemon.commit(&config);
        driver.poll();
        assert_eq!(driver.uids(), expected, "after the removal");
        assert_eq!(
            uids_with_sound(&driver),
            sound,
            "{target} after the removal"
        );

        let saved = daemon.runtime.virtual_slots().unwrap().to_toml().unwrap();
        daemon.end();
        driver.poll();
        let ParsedSlots::Read { table, .. } = VirtualSlotTable::from_toml(&saved) else {
            panic!("{saved}");
        };
        let daemon = Daemon::start(&shm_name, table, &config);
        driver.poll();
        assert_eq!(driver.uids(), expected, "after the start");
        assert_eq!(uids_with_sound(&driver), sound, "{target} after the start");
        daemon.end();
        drop(driver);
        let _ = ShmArena::unlink(&shm_name);
    }
}
