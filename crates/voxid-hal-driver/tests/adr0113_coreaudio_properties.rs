//! Integration tests for ADR 0113: CoreAudio COM UUID validation, property dispatch,
//! initialize sync, and get_zero_time_stamp (I2, I3, I4, A2).

#[cfg(target_os = "macos")]
mod macos_tests {
    use core::ffi::c_void;
    use core::mem::{offset_of, size_of};
    use std::time::Duration;

    use voxid::backend::{
        AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend, ShmArena,
        VirtualDeviceSpec,
    };
    use voxid_hal_driver::macos::{
        AudioBufferList, AudioObjectID, AudioObjectPropertyAddress,
        AudioServerPlugInDriverInterface, AudioServerPlugInHostInterface, Boolean, CFUUIDBytes,
        E_NOINTERFACE, Float64, I_UNKNOWN_UUID, K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION,
        K_AUDIO_HARDWARE_NO_ERROR, K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR,
        K_AUDIO_OBJECT_PLUGIN_OBJECT, K_AUDIO_OBJECT_PROPERTY_CONTROL_LIST,
        K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN, K_AUDIO_OBJECT_PROPERTY_ELEMENT_WILDCARD,
        K_AUDIO_OBJECT_PROPERTY_MANUFACTURER, K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL, K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT, K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST,
        K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID, K_AUDIO_SERVER_PLUGIN_TYPE_UUID,
        K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_INPUT_STREAM_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE,
        K_VOXID_OUTPUT_STREAM_ID_BASE, OSStatus, S_OK, UInt32, UInt64, attach_shm_monitor,
        poll_shm_names_once, voxid_hal_plugin_factory,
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

    unsafe extern "C" fn noop_properties_changed(
        _host: *mut AudioServerPlugInHostInterface,
        _object_id: AudioObjectID,
        _num_addresses: UInt32,
        _addresses: *const AudioObjectPropertyAddress,
    ) -> OSStatus {
        K_AUDIO_HARDWARE_NO_ERROR
    }

    fn plugin_type_uuid() -> CFUUIDBytes {
        CFUUIDBytes::from_bytes(K_AUDIO_SERVER_PLUGIN_TYPE_UUID)
    }

    fn create_valid_instance() -> (*mut c_void, &'static AudioServerPlugInDriverInterface) {
        let uuid_ref = unsafe { CFUUIDCreateFromUUIDBytes(core::ptr::null(), plugin_type_uuid()) };
        assert!(!uuid_ref.is_null());
        let inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), uuid_ref) };
        unsafe { CFRelease(uuid_ref) };
        assert!(!inst.is_null());
        let vtable = unsafe {
            &*(inst
                .cast::<*const AudioServerPlugInDriverInterface>()
                .read())
        };
        (inst, vtable)
    }

    #[test]
    fn adr0113_i2_a2_factory_and_query_interface_validate_uuids() {
        assert!(
            unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), core::ptr::null()) }.is_null(),
            "factory must reject null type_uuid"
        );
        let bad_uuid_ref = unsafe {
            CFUUIDCreateFromUUIDBytes(core::ptr::null(), CFUUIDBytes::from_bytes([0x11; 16]))
        };
        assert!(!bad_uuid_ref.is_null());
        let bad_inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), bad_uuid_ref) };
        unsafe { CFRelease(bad_uuid_ref) };
        assert!(bad_inst.is_null(), "factory must reject unknown type_uuid");

        let (inst, vtable) = create_valid_instance();

        let sentinel = 0xDEAD_BEEF_usize as *mut c_void;
        let mut out = sentinel;
        let bad_iid = CFUUIDBytes::from_bytes([0x22; 16]);
        let rc_bad = unsafe { (vtable.query_interface)(inst, bad_iid, &mut out) };
        assert_eq!(rc_bad, E_NOINTERFACE);
        assert_eq!(out, sentinel, "out must not be modified on E_NOINTERFACE");

        for valid_bytes in [I_UNKNOWN_UUID, K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID] {
            let mut iface_out: *mut c_void = core::ptr::null_mut();
            let rc = unsafe {
                (vtable.query_interface)(inst, CFUUIDBytes::from_bytes(valid_bytes), &mut iface_out)
            };
            assert_eq!(rc, S_OK);
            assert_eq!(iface_out, inst);
            let _ = unsafe { (vtable.release)(inst) };
        }

        let _ = unsafe { (vtable.release)(inst) };
    }

    #[test]
    fn adr0113_i3_a2_wildcard_element_plugin_lmak_and_is_property_settable() {
        let (inst, vtable) = create_valid_instance();

        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_OBJECT_PROPERTY_MANUFACTURER,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_WILDCARD,
        };
        assert_eq!(
            unsafe { (vtable.has_property)(inst, K_AUDIO_OBJECT_PLUGIN_OBJECT, 0, &addr) },
            1
        );

        let mut size: UInt32 = 0;
        let rc_size = unsafe {
            (vtable.get_property_data_size)(
                inst,
                K_AUDIO_OBJECT_PLUGIN_OBJECT,
                0,
                &addr,
                0,
                core::ptr::null(),
                &mut size,
            )
        };
        assert_eq!(rc_size, K_AUDIO_HARDWARE_NO_ERROR);
        assert_eq!(size, size_of::<*const c_void>() as UInt32);

        let mut cf_str: *const c_void = core::ptr::null();
        let mut got_size: UInt32 = 0;
        let rc_data = unsafe {
            (vtable.get_property_data)(
                inst,
                K_AUDIO_OBJECT_PLUGIN_OBJECT,
                0,
                &addr,
                0,
                core::ptr::null(),
                size,
                &mut got_size,
                (&mut cf_str as *mut *const c_void).cast(),
            )
        };
        assert_eq!(rc_data, K_AUDIO_HARDWARE_NO_ERROR);
        assert!(!cf_str.is_null());
        let mut buf = [0_i8; 64];
        assert!(unsafe { CFStringGetCString(cf_str, buf.as_mut_ptr(), 64, 0x0800_0100) });
        let value = unsafe { core::ffi::CStr::from_ptr(buf.as_ptr()) }
            .to_str()
            .unwrap();
        assert_eq!(value, "voxid");
        unsafe { CFRelease(cf_str) };

        let mut settable: Boolean = 1;
        let rc_settable_ok = unsafe {
            (vtable.is_property_settable)(
                inst,
                K_AUDIO_OBJECT_PLUGIN_OBJECT,
                0,
                &addr,
                &mut settable,
            )
        };
        assert_eq!(rc_settable_ok, K_AUDIO_HARDWARE_NO_ERROR);
        assert_eq!(settable, 0);

        let unknown_addr = AudioObjectPropertyAddress {
            selector: u32::from_be_bytes(*b"zzzz"),
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let rc_settable_unknown = unsafe {
            (vtable.is_property_settable)(
                inst,
                K_AUDIO_OBJECT_PLUGIN_OBJECT,
                0,
                &unknown_addr,
                &mut settable,
            )
        };
        assert_eq!(rc_settable_unknown, K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR);

        let _ = unsafe { (vtable.release)(inst) };
    }

    #[test]
    fn adr0113_i4_a2_device_ctrl_ownd_and_empty_scope_slay() {
        let shm_name = format!("/voxid-hal-t113-a-{}", std::process::id());
        let _ = ShmArena::unlink(&shm_name);
        let mut backend = MacOsShmAudioBackend::open_named(&shm_name).unwrap();
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "In1".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap();
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(1),
                name: "Out1".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap();

        let (inst, vtable) = create_valid_instance();
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        let _ = unsafe { poll_shm_names_once(inst) };

        // Device ctrl (ControlList) -> empty
        let ctrl_addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_OBJECT_PROPERTY_CONTROL_LIST,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        assert_eq!(
            unsafe { (vtable.has_property)(inst, K_VOXID_INPUT_DEVICE_ID_BASE, 0, &ctrl_addr) },
            1
        );
        let mut ctrl_size: UInt32 = 99;
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &ctrl_addr,
                    0,
                    core::ptr::null(),
                    &mut ctrl_size,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(ctrl_size, 0);

        // Device ownd with Input/Output scopes
        let read_owned = |dev_id: AudioObjectID, scope: UInt32| -> Vec<AudioObjectID> {
            let addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
                scope,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            assert_eq!(unsafe { (vtable.has_property)(inst, dev_id, 0, &addr) }, 1);
            let mut sz: UInt32 = 0;
            assert_eq!(
                unsafe {
                    (vtable.get_property_data_size)(
                        inst,
                        dev_id,
                        0,
                        &addr,
                        0,
                        core::ptr::null(),
                        &mut sz,
                    )
                },
                K_AUDIO_HARDWARE_NO_ERROR
            );
            let count = (sz as usize) / size_of::<AudioObjectID>();
            let mut buf = vec![0_u32; count];
            let mut got: UInt32 = 0;
            assert_eq!(
                unsafe {
                    (vtable.get_property_data)(
                        inst,
                        dev_id,
                        0,
                        &addr,
                        0,
                        core::ptr::null(),
                        sz,
                        &mut got,
                        buf.as_mut_ptr().cast(),
                    )
                },
                K_AUDIO_HARDWARE_NO_ERROR
            );
            buf
        };

        assert_eq!(
            read_owned(
                K_VOXID_INPUT_DEVICE_ID_BASE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT
            ),
            vec![K_VOXID_INPUT_STREAM_ID_BASE]
        );
        assert!(
            read_owned(
                K_VOXID_INPUT_DEVICE_ID_BASE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT
            )
            .is_empty()
        );
        assert_eq!(
            read_owned(
                K_VOXID_OUTPUT_DEVICE_ID_BASE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT
            ),
            vec![K_VOXID_OUTPUT_STREAM_ID_BASE]
        );
        assert!(
            read_owned(
                K_VOXID_OUTPUT_DEVICE_ID_BASE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT
            )
            .is_empty()
        );

        // Empty-scope slay returns offset_of!(AudioBufferList, m_buffers) zeroed bytes
        let slay_empty_addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let expected_empty_size = offset_of!(AudioBufferList, m_buffers) as UInt32;
        let mut slay_size: UInt32 = 0;
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &slay_empty_addr,
                    0,
                    core::ptr::null(),
                    &mut slay_size,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(slay_size, expected_empty_size);

        let mut raw = vec![0xAA_u8; expected_empty_size as usize];
        let mut got: UInt32 = 0;
        assert_eq!(
            unsafe {
                (vtable.get_property_data)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &slay_empty_addr,
                    0,
                    core::ptr::null(),
                    expected_empty_size,
                    &mut got,
                    raw.as_mut_ptr().cast(),
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(got, expected_empty_size);
        assert!(
            raw.iter().all(|&b| b == 0),
            "empty AudioBufferList header must be zeroed"
        );

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0113_a2_initialize_syncs_existing_shm_and_zero_time_stamp_advances() {
        let shm_name = format!("/voxid-hal-t113-b-{}", std::process::id());
        let _ = ShmArena::unlink(&shm_name);
        let mut backend = MacOsShmAudioBackend::open_named(&shm_name).unwrap();
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "PreExisting".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap();

        let (inst, vtable) = create_valid_instance();
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        // Do NOT call poll_shm_names_once manually; initialize() must perform initial sync.
        let mut host = AudioServerPlugInHostInterface {
            properties_changed: Some(noop_properties_changed),
            ..Default::default()
        };
        assert_eq!(
            unsafe {
                (vtable.initialize)(
                    inst,
                    (&mut host as *mut AudioServerPlugInHostInterface).cast(),
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );

        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut sz: UInt32 = 0;
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_AUDIO_OBJECT_PLUGIN_OBJECT,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    &mut sz,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(sz, size_of::<AudioObjectID>() as UInt32);

        let mut s1: Float64 = 0.0;
        let mut h1: UInt64 = 0;
        let mut seed1: UInt64 = 0;
        assert_eq!(
            unsafe {
                (vtable.get_zero_time_stamp)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &mut s1,
                    &mut h1,
                    &mut seed1,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        std::thread::sleep(Duration::from_millis(360));
        let mut s2: Float64 = 0.0;
        let mut h2: UInt64 = 0;
        let mut seed2: UInt64 = 0;
        assert_eq!(
            unsafe {
                (vtable.get_zero_time_stamp)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &mut s2,
                    &mut h2,
                    &mut seed2,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert!(s2 > s1, "sample_time must advance: s1={s1}, s2={s2}");
        assert!(h2 > h1, "host_time must advance: h1={h1}, h2={h2}");
        assert_eq!(seed1, seed2);

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0118_i1_factory_rejects_null_cfuuidref() {
        let inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), core::ptr::null()) };
        assert!(
            inst.is_null(),
            "factory must return null for null CFUUIDRef"
        );
    }

    #[test]
    fn adr0118_i2_factory_rejects_unknown_cfuuidref() {
        let bad_uuid = unsafe {
            CFUUIDCreateFromUUIDBytes(core::ptr::null(), CFUUIDBytes::from_bytes([0x11; 16]))
        };
        assert!(!bad_uuid.is_null());
        let inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), bad_uuid) };
        unsafe { CFRelease(bad_uuid) };
        assert!(
            inst.is_null(),
            "factory must return null for unknown CFUUIDRef"
        );
    }

    #[test]
    fn adr0118_i3_a1_a2_a3_factory_cfuuidref_roundtrip_and_query_interface() {
        let uuid_ref = unsafe { CFUUIDCreateFromUUIDBytes(core::ptr::null(), plugin_type_uuid()) };
        assert!(!uuid_ref.is_null());
        let inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), uuid_ref) };
        unsafe { CFRelease(uuid_ref) };
        assert!(
            !inst.is_null(),
            "factory must return non-null instance for kAudioServerPlugInTypeUUID CFUUIDRef"
        );

        let vtable = unsafe {
            &*(inst
                .cast::<*const AudioServerPlugInDriverInterface>()
                .read())
        };
        let mut iface_out: *mut c_void = core::ptr::null_mut();
        let rc = unsafe {
            (vtable.query_interface)(
                inst,
                CFUUIDBytes::from_bytes(K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID),
                &mut iface_out,
            )
        };
        assert_eq!(rc, S_OK);
        assert_eq!(iface_out, inst);

        let _ = unsafe { (vtable.release)(iface_out) };
        let _ = unsafe { (vtable.release)(inst) };
    }
}
