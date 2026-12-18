//! Integration tests for ADR 0131: `kAudioDevicePropertyIsHidden` (`'hidn'`),
//! `initialize()` sync notification suppression, `'piid'` bundle ID unification,
//! device property scope consistency, `nsrt`/`sfmt`/`pft ` `SetPropertyData`,
//! direction-specific `will_do_io_operation`, and C ABI types (`I1`–`I7`, `A1`–`A7`).

#[cfg(target_os = "macos")]
mod macos_tests {
    use core::ffi::c_void;
    use core::mem::size_of;
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use voxid::backend::{
        AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend, ShmArena,
        VirtualDeviceSpec,
    };
    use voxid::driver::DRIVER_BUNDLE_ID;
    use voxid_hal_driver::macos::{
        AudioObjectID, AudioObjectPropertyAddress, AudioServerPlugInDriverInterface,
        AudioServerPlugInHostInterface, AudioStreamBasicDescription, Boolean, CFUUIDBytes, Float64,
        K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE, K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE,
        K_AUDIO_DEVICE_PROPERTY_DEVICE_UID, K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN,
        K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
        K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD, K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR,
        K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR, K_AUDIO_HARDWARE_NO_ERROR,
        K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR, K_AUDIO_OBJECT_PLUGIN_OBJECT,
        K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN, K_AUDIO_OBJECT_PROPERTY_NAME,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL, K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT, K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD,
        K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID, K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST,
        K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
        K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX, K_AUDIO_SERVER_PLUGIN_TYPE_UUID,
        K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT, K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT,
        K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_INPUT_STREAM_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE,
        K_VOXID_OUTPUT_STREAM_ID_BASE, OSStatus, UInt32, attach_shm_monitor, pid_t,
        poll_shm_names_once, voxid_hal_plugin_factory,
    };

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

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

    static INIT_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
    static INIT_NOTIFY_COUNT: AtomicU32 = AtomicU32::new(0);
    static CALLED_DURING_INIT: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn counting_properties_changed(
        _host: *mut AudioServerPlugInHostInterface,
        _object_id: AudioObjectID,
        _num_addresses: UInt32,
        _addresses: *const AudioObjectPropertyAddress,
    ) -> OSStatus {
        INIT_NOTIFY_COUNT.fetch_add(1, Ordering::SeqCst);
        if INIT_IN_PROGRESS.load(Ordering::SeqCst) {
            CALLED_DURING_INIT.store(true, Ordering::SeqCst);
        }
        K_AUDIO_HARDWARE_NO_ERROR
    }

    fn default_host() -> AudioServerPlugInHostInterface {
        AudioServerPlugInHostInterface {
            properties_changed: Some(counting_properties_changed),
            copy_from_storage: None,
            write_to_storage: None,
            delete_from_storage: None,
            request_device_configuration_change: None,
        }
    }

    fn create_driver_instance() -> (*mut c_void, &'static AudioServerPlugInDriverInterface) {
        let uuid_ref = unsafe {
            CFUUIDCreateFromUUIDBytes(
                core::ptr::null(),
                CFUUIDBytes::from_bytes(K_AUDIO_SERVER_PLUGIN_TYPE_UUID),
            )
        };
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

    fn setup_shm_with_input_and_output(shm_name: &str) -> MacOsShmAudioBackend {
        let _ = ShmArena::unlink(shm_name);
        let mut backend = MacOsShmAudioBackend::open_named(shm_name).unwrap();
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Voxid In".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap();
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(1),
                name: "Voxid Out".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap();
        backend
    }

    #[test]
    fn adr0131_i1_a1_is_hidden_property_returns_zero_for_all_device_scopes() {
        let shm_name = format!("/voxid-t131-i1-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            for scope in [
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD,
            ] {
                let addr = AudioObjectPropertyAddress {
                    selector: K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN,
                    scope,
                    element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
                };
                assert_eq!(
                    unsafe { (vtable.has_property)(inst, dev_id, 0, &addr) },
                    1,
                    "has_property('hidn') must be 1 for dev={dev_id}, scope={scope:#x}"
                );

                let mut size: UInt32 = 0;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data_size)(
                            inst,
                            dev_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            &mut size,
                        )
                    },
                    K_AUDIO_HARDWARE_NO_ERROR
                );
                assert_eq!(size, size_of::<UInt32>() as UInt32);

                let mut hidden: UInt32 = 1;
                let mut got_size: UInt32 = 0;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data)(
                            inst,
                            dev_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            size,
                            &mut got_size,
                            (&raw mut hidden).cast::<c_void>(),
                        )
                    },
                    K_AUDIO_HARDWARE_NO_ERROR
                );
                assert_eq!(got_size, size_of::<UInt32>() as UInt32);
                assert_eq!(hidden, 0);
            }
        }

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0131_i2_a2_initialize_does_not_emit_properties_changed_synchronously() {
        let shm_name = format!("/voxid-t131-i2-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();

        let mut host = default_host();
        INIT_NOTIFY_COUNT.store(0, Ordering::SeqCst);
        CALLED_DURING_INIT.store(false, Ordering::SeqCst);
        INIT_IN_PROGRESS.store(true, Ordering::SeqCst);

        let rc = unsafe {
            (vtable.initialize)(
                inst,
                (&mut host as *mut AudioServerPlugInHostInterface).cast(),
            )
        };
        INIT_IN_PROGRESS.store(false, Ordering::SeqCst);

        assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
        assert!(
            !CALLED_DURING_INIT.load(Ordering::SeqCst),
            "properties_changed must not be invoked synchronously during initialize()"
        );
        assert_eq!(
            INIT_NOTIFY_COUNT.load(Ordering::SeqCst),
            0,
            "initialize() must not emit synchronous PropertiesChanged notifications"
        );

        // Devices must still be attached and visible after initialize().
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut size: UInt32 = 0;
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_AUDIO_OBJECT_PLUGIN_OBJECT,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    &mut size,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(size, (2 * size_of::<AudioObjectID>()) as UInt32);

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0131_i3_a3_plugin_bundle_id_matches_driver_bundle_id() {
        let (inst, vtable) = create_driver_instance();
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };

        let mut cf_str: *const c_void = core::ptr::null();
        let mut got_size: UInt32 = 0;
        assert_eq!(
            unsafe {
                (vtable.get_property_data)(
                    inst,
                    K_AUDIO_OBJECT_PLUGIN_OBJECT,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    size_of::<*const c_void>() as UInt32,
                    &mut got_size,
                    (&raw mut cf_str).cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert!(!cf_str.is_null());

        let mut buf = [0_i8; 128];
        let ok = unsafe {
            CFStringGetCString(
                cf_str,
                buf.as_mut_ptr(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        assert!(ok);
        let bundle_id = unsafe { core::ffi::CStr::from_ptr(buf.as_ptr()) }
            .to_str()
            .expect("utf8");
        assert_eq!(bundle_id, DRIVER_BUNDLE_ID);
        unsafe { CFRelease(cf_str) };

        let _ = unsafe { (vtable.release)(inst) };
    }

    #[test]
    fn adr0131_i4_a4_device_property_scope_consistency() {
        let shm_name = format!("/voxid-t131-i4-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        let generic_selectors = [
            K_AUDIO_OBJECT_PROPERTY_NAME,
            K_AUDIO_DEVICE_PROPERTY_DEVICE_UID,
            K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE,
            K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
            K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
            K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD,
        ];

        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            for selector in generic_selectors {
                for scope in [
                    K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
                    K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                ] {
                    let addr = AudioObjectPropertyAddress {
                        selector,
                        scope,
                        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
                    };
                    assert_eq!(
                        unsafe { (vtable.has_property)(inst, dev_id, 0, &addr) },
                        0,
                        "generic selector {selector:#x} must return has=0 for scope {scope:#x}"
                    );
                    let mut size: UInt32 = 99;
                    assert_eq!(
                        unsafe {
                            (vtable.get_property_data_size)(
                                inst,
                                dev_id,
                                0,
                                &addr,
                                0,
                                core::ptr::null(),
                                &mut size,
                            )
                        },
                        K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                    );
                    let mut buf = [0_u8; 64];
                    let mut out_size: UInt32 = 99;
                    assert_eq!(
                        unsafe {
                            (vtable.get_property_data)(
                                inst,
                                dev_id,
                                0,
                                &addr,
                                0,
                                core::ptr::null(),
                                buf.len() as UInt32,
                                &mut out_size,
                                buf.as_mut_ptr().cast::<c_void>(),
                            )
                        },
                        K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                    );
                }
            }
        }

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0131_i5_a5_nsrt_sfmt_pft_set_property_data_validation() {
        let shm_name = format!("/voxid-t131-i5-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        // 1. Device 'nsrt'
        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            let addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            let mut settable: Boolean = 0;
            assert_eq!(
                unsafe { (vtable.is_property_settable)(inst, dev_id, 0, &addr, &mut settable) },
                K_AUDIO_HARDWARE_NO_ERROR
            );
            assert_eq!(settable, 1);

            let valid_rate: Float64 = 48_000.0;
            assert_eq!(
                unsafe {
                    (vtable.set_property_data)(
                        inst,
                        dev_id,
                        0,
                        &addr,
                        0,
                        core::ptr::null(),
                        size_of::<Float64>() as UInt32,
                        (&raw const valid_rate).cast::<c_void>(),
                    )
                },
                K_AUDIO_HARDWARE_NO_ERROR
            );

            let invalid_rate: Float64 = 44_100.0;
            assert_eq!(
                unsafe {
                    (vtable.set_property_data)(
                        inst,
                        dev_id,
                        0,
                        &addr,
                        0,
                        core::ptr::null(),
                        size_of::<Float64>() as UInt32,
                        (&raw const invalid_rate).cast::<c_void>(),
                    )
                },
                K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR
            );

            assert_eq!(
                unsafe {
                    (vtable.set_property_data)(
                        inst,
                        dev_id,
                        0,
                        &addr,
                        0,
                        core::ptr::null(),
                        4,
                        (&raw const valid_rate).cast::<c_void>(),
                    )
                },
                K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR
            );
        }

        // 2. Stream 'sfmt' and 'pft '
        for stream_id in [K_VOXID_INPUT_STREAM_ID_BASE, K_VOXID_OUTPUT_STREAM_ID_BASE] {
            for selector in [
                K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT,
                K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT,
            ] {
                let addr = AudioObjectPropertyAddress {
                    selector,
                    scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                    element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
                };
                let mut settable: Boolean = 0;
                assert_eq!(
                    unsafe {
                        (vtable.is_property_settable)(inst, stream_id, 0, &addr, &mut settable)
                    },
                    K_AUDIO_HARDWARE_NO_ERROR
                );
                assert_eq!(settable, 1);

                let mut current_asbd = AudioStreamBasicDescription {
                    m_sample_rate: 0.0,
                    m_format_id: 0,
                    m_format_flags: 0,
                    m_bytes_per_packet: 0,
                    m_frames_per_packet: 0,
                    m_bytes_per_frame: 0,
                    m_channels_per_frame: 0,
                    m_bits_per_channel: 0,
                    m_reserved: 0,
                };
                let mut out_size: UInt32 = 0;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data)(
                            inst,
                            stream_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            size_of::<AudioStreamBasicDescription>() as UInt32,
                            &mut out_size,
                            (&raw mut current_asbd).cast::<c_void>(),
                        )
                    },
                    K_AUDIO_HARDWARE_NO_ERROR
                );

                assert_eq!(
                    unsafe {
                        (vtable.set_property_data)(
                            inst,
                            stream_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            size_of::<AudioStreamBasicDescription>() as UInt32,
                            (&raw const current_asbd).cast::<c_void>(),
                        )
                    },
                    K_AUDIO_HARDWARE_NO_ERROR
                );

                let mut bad_rate_asbd = current_asbd;
                bad_rate_asbd.m_sample_rate = 44_100.0;
                assert_eq!(
                    unsafe {
                        (vtable.set_property_data)(
                            inst,
                            stream_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            size_of::<AudioStreamBasicDescription>() as UInt32,
                            (&raw const bad_rate_asbd).cast::<c_void>(),
                        )
                    },
                    K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR
                );

                let mut bad_ch_asbd = current_asbd;
                bad_ch_asbd.m_channels_per_frame = 1;
                assert_eq!(
                    unsafe {
                        (vtable.set_property_data)(
                            inst,
                            stream_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            size_of::<AudioStreamBasicDescription>() as UInt32,
                            (&raw const bad_ch_asbd).cast::<c_void>(),
                        )
                    },
                    K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR
                );

                assert_eq!(
                    unsafe {
                        (vtable.set_property_data)(
                            inst,
                            stream_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            8,
                            (&raw const current_asbd).cast::<c_void>(),
                        )
                    },
                    K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR
                );
            }
        }

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0131_i6_a6_will_do_io_operation_separates_input_and_output_directions() {
        let (inst, vtable) = create_driver_instance();

        let cases = [
            (
                K_VOXID_INPUT_DEVICE_ID_BASE,
                K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
                1,
            ),
            (
                K_VOXID_INPUT_DEVICE_ID_BASE,
                K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                0,
            ),
            (
                K_VOXID_OUTPUT_DEVICE_ID_BASE,
                K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                1,
            ),
            (
                K_VOXID_OUTPUT_DEVICE_ID_BASE,
                K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
                0,
            ),
            (
                K_VOXID_INPUT_DEVICE_ID_BASE,
                u32::from_be_bytes(*b"noop"),
                0,
            ),
            (
                9999,
                K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
                0,
            ),
            (
                9999,
                K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                0,
            ),
        ];

        for (dev_id, op, expected) in cases {
            let mut will_do: Boolean = 99;
            let mut in_place: Boolean = 99;
            assert_eq!(
                unsafe {
                    (vtable.will_do_io_operation)(inst, dev_id, 0, op, &mut will_do, &mut in_place)
                },
                K_AUDIO_HARDWARE_NO_ERROR
            );
            assert_eq!(
                will_do, expected,
                "dev_id={dev_id} op={op:#x} expected={expected}, got={will_do}"
            );
        }

        let _ = unsafe { (vtable.release)(inst) };
    }

    #[test]
    fn adr0131_i7_a7_c_abi_host_interface_size_and_pid_t() {
        assert_eq!(size_of::<AudioServerPlugInHostInterface>(), 40);
        assert_eq!(size_of::<pid_t>(), size_of::<i32>());

        let (inst, vtable) = create_driver_instance();
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let pid: pid_t = -1;
        assert_eq!(
            unsafe { (vtable.has_property)(inst, K_AUDIO_OBJECT_PLUGIN_OBJECT, pid, &addr) },
            1
        );
        let _ = unsafe { (vtable.release)(inst) };
    }
}
