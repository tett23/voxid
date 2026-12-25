// `attach_shm`, `sync_names_from_shm`, and `ShmArena` exist only on Unix.
#![cfg(unix)]

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, ShmArena, VirtualDeviceSpec,
};
use voxid::driver::SHM_PROTOCOL_VERSION;
use voxid_hal_driver::HalDriverState;

#[test]
fn adr0050_a1_hal_driver_state_rename_updates_list_and_shm() {
    let shm_name = format!("/voxid-hal-adr0050-{}", std::process::id());
    let mut arena = ShmArena::create_or_open(&shm_name).unwrap();
    arena.initialize_arena(SHM_PROTOCOL_VERSION, std::process::id());

    let mut producer = HalDriverState::new();
    producer
        .attach_shm(&shm_name, SHM_PROTOCOL_VERSION)
        .unwrap();
    producer
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Virtual Mic".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();

    let mut consumer = HalDriverState::new();
    consumer
        .attach_shm(&shm_name, SHM_PROTOCOL_VERSION)
        .unwrap();
    consumer
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Virtual Mic".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();

    producer.rename_device(DeviceId(0), "Main Mic").unwrap();
    assert_eq!(producer.list_devices()[0].name, "Main Mic");

    let changed = consumer.sync_names_from_shm();
    assert_eq!(changed, vec![DeviceId(0)]);
    assert_eq!(consumer.list_devices()[0].name, "Main Mic");

    drop(consumer);
    drop(producer);
    drop(arena);
    let _ = ShmArena::unlink(&shm_name);
}

#[cfg(target_os = "macos")]
mod macos_tests {
    use core::ffi::c_void;
    use core::mem::size_of;
    use std::sync::atomic::{AtomicU32, Ordering};

    use voxid::backend::{
        AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend, ShmArena,
        VirtualDeviceSpec,
    };
    use voxid_hal_driver::macos::{
        AudioObjectID, AudioObjectPropertyAddress, AudioServerPlugInDriverInterface,
        AudioServerPlugInHostInterface, CFUUIDBytes, K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING,
        K_AUDIO_HARDWARE_NO_ERROR, K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        K_AUDIO_OBJECT_PROPERTY_NAME, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        K_AUDIO_SERVER_PLUGIN_TYPE_UUID, OSStatus, UInt32, poll_shm_names_once,
        set_monitored_shm_name, set_object_display_name, voxid_hal_plugin_factory,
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

    static NOTIFY_COUNT: AtomicU32 = AtomicU32::new(0);
    static LAST_OBJECT_ID: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn mock_properties_changed(
        _host: *mut AudioServerPlugInHostInterface,
        object_id: AudioObjectID,
        num_addresses: UInt32,
        addresses: *const AudioObjectPropertyAddress,
    ) -> OSStatus {
        if object_id == 10 {
            assert_eq!(num_addresses, 2);
        }
        assert!(!addresses.is_null());
        NOTIFY_COUNT.fetch_add(1, Ordering::Relaxed);
        LAST_OBJECT_ID.store(object_id, Ordering::Relaxed);
        K_AUDIO_HARDWARE_NO_ERROR
    }

    #[test]
    fn adr0050_a2_macos_hal_property_dispatch_and_properties_changed() {
        let mut host = AudioServerPlugInHostInterface {
            properties_changed: Some(mock_properties_changed),
            ..Default::default()
        };
        let plugin_uuid = unsafe {
            CFUUIDCreateFromUUIDBytes(
                core::ptr::null(),
                CFUUIDBytes::from_bytes(K_AUDIO_SERVER_PLUGIN_TYPE_UUID),
            )
        };
        assert!(!plugin_uuid.is_null());
        let inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), plugin_uuid) };
        unsafe { CFRelease(plugin_uuid) };
        assert!(!inst.is_null());
        let vtable = unsafe {
            &*(inst
                .cast::<*const AudioServerPlugInDriverInterface>()
                .read())
        };

        let shm_name = format!("/voxid-t050-{}", std::process::id());
        let _ = ShmArena::unlink(&shm_name);
        // Before `initialize`, which starts watching the default name.
        unsafe { set_monitored_shm_name(inst, &shm_name) };

        let init_rc = unsafe {
            (vtable.initialize)(
                inst,
                (&mut host as *mut AudioServerPlugInHostInterface).cast(),
            )
        };
        assert_eq!(init_rc, K_AUDIO_HARDWARE_NO_ERROR);

        let mut backend = MacOsShmAudioBackend::open_named(&shm_name).expect("open_named");
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Virtual Mic".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .expect("add_device");
        unsafe {
            let _ = poll_shm_names_once(inst);
        }

        NOTIFY_COUNT.store(0, Ordering::Relaxed);
        unsafe { set_object_display_name(inst, 10, "Main Mic") };
        assert_eq!(NOTIFY_COUNT.load(Ordering::Relaxed), 1);
        assert_eq!(LAST_OBJECT_ID.load(Ordering::Relaxed), 10);

        for selector in [
            K_AUDIO_OBJECT_PROPERTY_NAME,
            K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING,
        ] {
            let addr = AudioObjectPropertyAddress {
                selector,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            assert_eq!(unsafe { (vtable.has_property)(inst, 10, 0, &addr) }, 1);

            let mut out_size: UInt32 = 0;
            let rc_size = unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    10,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    &mut out_size,
                )
            };
            assert_eq!(rc_size, K_AUDIO_HARDWARE_NO_ERROR);
            assert_eq!(out_size as usize, size_of::<*const c_void>());

            let mut cf_ref: *const c_void = core::ptr::null();
            let mut got_size: UInt32 = 0;
            let rc_data = unsafe {
                (vtable.get_property_data)(
                    inst,
                    10,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    out_size,
                    &mut got_size,
                    (&mut cf_ref as *mut *const c_void).cast(),
                )
            };
            assert_eq!(rc_data, K_AUDIO_HARDWARE_NO_ERROR);
            assert!(!cf_ref.is_null());

            let mut buf = [0_i8; 128];
            let ok = unsafe { CFStringGetCString(cf_ref, buf.as_mut_ptr(), 128, 0x0800_0100) };
            assert!(ok);
            let s = unsafe { core::ffi::CStr::from_ptr(buf.as_ptr()) }
                .to_str()
                .unwrap();
            assert_eq!(s, "Main Mic");
            unsafe { CFRelease(cf_ref) };
        }

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }
}
