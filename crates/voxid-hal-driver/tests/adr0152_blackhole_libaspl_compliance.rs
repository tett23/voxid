//! Integration tests for ADR 0152: BlackHole and libASPL compliance
//! (`'akin'`, `'dch2'`, `'srnd'`, `'icon'`, PlugIn `'stdv'`, I/O scope restriction,
//! `kAudioHardwareBadObjectError`, and `kAudioHardwareUnsupportedOperationError`).

#[cfg(target_os = "macos")]
mod macos_tests {
    use core::ffi::c_void;
    use core::mem::size_of;

    use voxid::backend::{
        AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend, ShmArena,
        VirtualDeviceSpec,
    };
    use voxid_hal_driver::macos::{
        AudioObjectID, AudioObjectPropertyAddress, AudioServerPlugInDriverInterface,
        AudioServerPlugInHostInterface, Boolean, CFUUIDBytes, K_AUDIO_CHANNEL_LABEL_LEFT,
        K_AUDIO_CHANNEL_LABEL_RIGHT, K_AUDIO_CHANNEL_LAYOUT_TAG_USE_CHANNEL_DESCRIPTIONS,
        K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_DEVICE,
        K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_SYSTEM_DEVICE, K_AUDIO_DEVICE_PROPERTY_ICON,
        K_AUDIO_DEVICE_PROPERTY_LATENCY, K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT,
        K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO,
        K_AUDIO_DEVICE_PROPERTY_RELATED_DEVICES, K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET,
        K_AUDIO_HARDWARE_BAD_OBJECT_ERROR, K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR,
        K_AUDIO_HARDWARE_NO_ERROR, K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR,
        K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR, K_AUDIO_OBJECT_PLUGIN_OBJECT,
        K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN, K_AUDIO_OBJECT_PROPERTY_NAME,
        K_AUDIO_OBJECT_PROPERTY_OWNER, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT, K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD, K_AUDIO_OBJECT_UNKNOWN,
        K_AUDIO_SERVER_PLUGIN_TYPE_UUID, K_VOXID_INPUT_DEVICE_ID_BASE,
        K_VOXID_INPUT_STREAM_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_STREAM_ID_BASE,
        OSStatus, PreferredStereoChannelLayout, UInt32, attach_shm_monitor, poll_shm_names_once,
        voxid_hal_plugin_factory,
    };

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFUUIDCreateFromUUIDBytes(alloc: *const c_void, bytes: CFUUIDBytes) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    unsafe extern "C" fn noop_properties_changed(
        _host: *mut AudioServerPlugInHostInterface,
        _object_id: AudioObjectID,
        _num_addresses: UInt32,
        _addresses: *const AudioObjectPropertyAddress,
    ) -> OSStatus {
        K_AUDIO_HARDWARE_NO_ERROR
    }

    fn default_host() -> AudioServerPlugInHostInterface {
        AudioServerPlugInHostInterface {
            properties_changed: Some(noop_properties_changed),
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
    fn adr0152_i1_related_devices_returns_self_id() {
        let shm_name = format!("/voxid-t152-i1-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        let mut host = default_host();
        assert_eq!(
            unsafe { (vtable.initialize)(inst, (&raw mut host).cast::<c_void>()) },
            0
        );
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            let addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_DEVICE_PROPERTY_RELATED_DEVICES,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            assert_eq!(unsafe { (vtable.has_property)(inst, dev_id, 0, &addr) }, 1);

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
            assert_eq!(size as usize, size_of::<AudioObjectID>());

            let mut related: AudioObjectID = 0;
            let mut out_size: UInt32 = 0;
            assert_eq!(
                unsafe {
                    (vtable.get_property_data)(
                        inst,
                        dev_id,
                        0,
                        &addr,
                        0,
                        core::ptr::null(),
                        size_of::<AudioObjectID>() as UInt32,
                        &mut out_size,
                        (&raw mut related).cast::<c_void>(),
                    )
                },
                K_AUDIO_HARDWARE_NO_ERROR
            );
            assert_eq!(out_size as usize, size_of::<AudioObjectID>());
            assert_eq!(related, dev_id);
        }

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0152_i2_a4_preferred_channels_for_stereo_io_scope_and_size() {
        let shm_name = format!("/voxid-t152-i2-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        let mut host = default_host();
        assert_eq!(
            unsafe { (vtable.initialize)(inst, (&raw mut host).cast::<c_void>()) },
            0
        );
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            let global_addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            assert_eq!(
                unsafe { (vtable.has_property)(inst, dev_id, 0, &global_addr) },
                0
            );
            let mut size: UInt32 = 99;
            assert_eq!(
                unsafe {
                    (vtable.get_property_data_size)(
                        inst,
                        dev_id,
                        0,
                        &global_addr,
                        0,
                        core::ptr::null(),
                        &mut size,
                    )
                },
                K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
            );
            let mut dummy = [0_u32; 2];
            let mut out_size: UInt32 = 99;
            assert_eq!(
                unsafe {
                    (vtable.get_property_data)(
                        inst,
                        dev_id,
                        0,
                        &global_addr,
                        0,
                        core::ptr::null(),
                        size_of::<[UInt32; 2]>() as UInt32,
                        &mut out_size,
                        dummy.as_mut_ptr().cast::<c_void>(),
                    )
                },
                K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
            );

            for scope in [
                K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
            ] {
                let addr = AudioObjectPropertyAddress {
                    selector: K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO,
                    scope,
                    element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
                };
                assert_eq!(unsafe { (vtable.has_property)(inst, dev_id, 0, &addr) }, 1);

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
                assert_eq!(size, 8);

                let mut channels = [0_u32; 2];
                let mut out_size: UInt32 = 0;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data)(
                            inst,
                            dev_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            8,
                            &mut out_size,
                            channels.as_mut_ptr().cast::<c_void>(),
                        )
                    },
                    K_AUDIO_HARDWARE_NO_ERROR
                );
                assert_eq!(out_size, 8);
                assert_eq!(channels, [1, 2]);

                // A4: undersized buffer must return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR
                let mut small_out_size: UInt32 = 99;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data)(
                            inst,
                            dev_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            4,
                            &mut small_out_size,
                            channels.as_mut_ptr().cast::<c_void>(),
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
    fn adr0152_i3_a4_preferred_channel_layout_io_scope_and_size() {
        let shm_name = format!("/voxid-t152-i3-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        let mut host = default_host();
        assert_eq!(
            unsafe { (vtable.initialize)(inst, (&raw mut host).cast::<c_void>()) },
            0
        );
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        assert_eq!(size_of::<PreferredStereoChannelLayout>(), 52);

        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            let global_addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            assert_eq!(
                unsafe { (vtable.has_property)(inst, dev_id, 0, &global_addr) },
                0
            );
            let mut size: UInt32 = 99;
            assert_eq!(
                unsafe {
                    (vtable.get_property_data_size)(
                        inst,
                        dev_id,
                        0,
                        &global_addr,
                        0,
                        core::ptr::null(),
                        &mut size,
                    )
                },
                K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
            );

            for scope in [
                K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
            ] {
                let addr = AudioObjectPropertyAddress {
                    selector: K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT,
                    scope,
                    element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
                };
                assert_eq!(unsafe { (vtable.has_property)(inst, dev_id, 0, &addr) }, 1);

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
                assert_eq!(size, 52);

                let mut layout = PreferredStereoChannelLayout {
                    m_channel_layout_tag: 99,
                    m_channel_bitmap: 99,
                    m_number_channel_descriptions: 99,
                    m_channel_descriptions: [voxid_hal_driver::macos::AudioChannelDescription {
                        m_channel_label: 0,
                        m_channel_flags: 1,
                        m_coordinates: [1.0; 3],
                    }; 2],
                };
                let mut out_size: UInt32 = 0;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data)(
                            inst,
                            dev_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            52,
                            &mut out_size,
                            (&raw mut layout).cast::<c_void>(),
                        )
                    },
                    K_AUDIO_HARDWARE_NO_ERROR
                );
                assert_eq!(out_size, 52);
                assert_eq!(
                    layout.m_channel_layout_tag,
                    K_AUDIO_CHANNEL_LAYOUT_TAG_USE_CHANNEL_DESCRIPTIONS
                );
                assert_eq!(layout.m_channel_bitmap, 0);
                assert_eq!(layout.m_number_channel_descriptions, 2);
                assert_eq!(
                    layout.m_channel_descriptions[0].m_channel_label,
                    K_AUDIO_CHANNEL_LABEL_LEFT
                );
                assert_eq!(
                    layout.m_channel_descriptions[1].m_channel_label,
                    K_AUDIO_CHANNEL_LABEL_RIGHT
                );
                assert_eq!(layout.m_channel_descriptions[0].m_channel_flags, 0);
                assert_eq!(layout.m_channel_descriptions[1].m_channel_flags, 0);

                // A4: undersized buffer (12 < 52) must return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR
                let mut small_out_size: UInt32 = 99;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data)(
                            inst,
                            dev_id,
                            0,
                            &addr,
                            0,
                            core::ptr::null(),
                            12,
                            &mut small_out_size,
                            (&raw mut layout).cast::<c_void>(),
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
    fn adr0152_i4_plugin_owner_returns_unknown_object() {
        let (inst, vtable) = create_driver_instance();
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_OBJECT_PROPERTY_OWNER,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        assert_eq!(
            unsafe { (vtable.has_property)(inst, K_AUDIO_OBJECT_PLUGIN_OBJECT, 0, &addr) },
            1
        );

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
        assert_eq!(size as usize, size_of::<AudioObjectID>());

        let mut owner: AudioObjectID = 999;
        let mut out_size: UInt32 = 0;
        assert_eq!(
            unsafe {
                (vtable.get_property_data)(
                    inst,
                    K_AUDIO_OBJECT_PLUGIN_OBJECT,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    size_of::<AudioObjectID>() as UInt32,
                    &mut out_size,
                    (&raw mut owner).cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(out_size as usize, size_of::<AudioObjectID>());
        assert_eq!(owner, K_AUDIO_OBJECT_UNKNOWN);

        let _ = unsafe { (vtable.release)(inst) };
    }

    #[test]
    fn adr0152_i5_safety_offset_latency_and_default_flags_require_io_scope() {
        let shm_name = format!("/voxid-t152-i5-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        let mut host = default_host();
        assert_eq!(
            unsafe { (vtable.initialize)(inst, (&raw mut host).cast::<c_void>()) },
            0
        );
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        let io_selectors = [
            K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_DEVICE,
            K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_SYSTEM_DEVICE,
            K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET,
            K_AUDIO_DEVICE_PROPERTY_LATENCY,
        ];

        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            for selector in io_selectors {
                let global_addr = AudioObjectPropertyAddress {
                    selector,
                    scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                    element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
                };
                assert_eq!(
                    unsafe { (vtable.has_property)(inst, dev_id, 0, &global_addr) },
                    0
                );
                let mut size: UInt32 = 99;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data_size)(
                            inst,
                            dev_id,
                            0,
                            &global_addr,
                            0,
                            core::ptr::null(),
                            &mut size,
                        )
                    },
                    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                );
                let mut val: UInt32 = 99;
                let mut out_size: UInt32 = 99;
                assert_eq!(
                    unsafe {
                        (vtable.get_property_data)(
                            inst,
                            dev_id,
                            0,
                            &global_addr,
                            0,
                            core::ptr::null(),
                            size_of::<UInt32>() as UInt32,
                            &mut out_size,
                            (&raw mut val).cast::<c_void>(),
                        )
                    },
                    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                );

                for scope in [
                    K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
                    K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
                    K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD,
                ] {
                    let addr = AudioObjectPropertyAddress {
                        selector,
                        scope,
                        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
                    };
                    assert_eq!(unsafe { (vtable.has_property)(inst, dev_id, 0, &addr) }, 1);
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
                    assert_eq!(size as usize, size_of::<UInt32>());
                    let mut val: UInt32 = 99;
                    let mut out_size: UInt32 = 0;
                    assert_eq!(
                        unsafe {
                            (vtable.get_property_data)(
                                inst,
                                dev_id,
                                0,
                                &addr,
                                0,
                                core::ptr::null(),
                                size_of::<UInt32>() as UInt32,
                                &mut out_size,
                                (&raw mut val).cast::<c_void>(),
                            )
                        },
                        K_AUDIO_HARDWARE_NO_ERROR
                    );
                }
            }
        }

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0152_i6_unknown_and_absent_objects_return_bad_object_error() {
        let shm_name = format!("/voxid-t152-i6-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        let mut host = default_host();
        assert_eq!(
            unsafe { (vtable.initialize)(inst, (&raw mut host).cast::<c_void>()) },
            0
        );
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        let name_addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_OBJECT_PROPERTY_NAME,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };

        for bad_id in [
            9999_u32,
            K_VOXID_INPUT_DEVICE_ID_BASE + 1,
            K_VOXID_OUTPUT_DEVICE_ID_BASE + 1,
            K_VOXID_INPUT_STREAM_ID_BASE + 1,
            K_VOXID_OUTPUT_STREAM_ID_BASE + 1,
        ] {
            assert_eq!(
                unsafe { (vtable.has_property)(inst, bad_id, 0, &name_addr) },
                0
            );
            let mut settable: Boolean = 1;
            assert_eq!(
                unsafe {
                    (vtable.is_property_settable)(inst, bad_id, 0, &name_addr, &mut settable)
                },
                K_AUDIO_HARDWARE_BAD_OBJECT_ERROR
            );
            let mut size: UInt32 = 99;
            assert_eq!(
                unsafe {
                    (vtable.get_property_data_size)(
                        inst,
                        bad_id,
                        0,
                        &name_addr,
                        0,
                        core::ptr::null(),
                        &mut size,
                    )
                },
                K_AUDIO_HARDWARE_BAD_OBJECT_ERROR
            );
            let mut buf = [0_u8; 16];
            let mut out_size: UInt32 = 99;
            assert_eq!(
                unsafe {
                    (vtable.get_property_data)(
                        inst,
                        bad_id,
                        0,
                        &name_addr,
                        0,
                        core::ptr::null(),
                        buf.len() as UInt32,
                        &mut out_size,
                        buf.as_mut_ptr().cast::<c_void>(),
                    )
                },
                K_AUDIO_HARDWARE_BAD_OBJECT_ERROR
            );
            let val: UInt32 = 0;
            assert_eq!(
                unsafe {
                    (vtable.set_property_data)(
                        inst,
                        bad_id,
                        0,
                        &name_addr,
                        0,
                        core::ptr::null(),
                        size_of::<UInt32>() as UInt32,
                        (&raw const val).cast::<c_void>(),
                    )
                },
                K_AUDIO_HARDWARE_BAD_OBJECT_ERROR
            );
        }

        // Valid device ID with unknown property must return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR.
        let unknown_prop = AudioObjectPropertyAddress {
            selector: u32::from_be_bytes(*b"xxxx"),
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        assert_eq!(
            unsafe { (vtable.has_property)(inst, K_VOXID_INPUT_DEVICE_ID_BASE, 0, &unknown_prop) },
            0
        );
        let mut settable: Boolean = 1;
        assert_eq!(
            unsafe {
                (vtable.is_property_settable)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &unknown_prop,
                    &mut settable,
                )
            },
            K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
        );
        let mut size: UInt32 = 99;
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &unknown_prop,
                    0,
                    core::ptr::null(),
                    &mut size,
                )
            },
            K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
        );
        let mut buf = [0_u8; 16];
        let mut out_size: UInt32 = 99;
        assert_eq!(
            unsafe {
                (vtable.get_property_data)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &unknown_prop,
                    0,
                    core::ptr::null(),
                    buf.len() as UInt32,
                    &mut out_size,
                    buf.as_mut_ptr().cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
        );
        let val: UInt32 = 0;
        assert_eq!(
            unsafe {
                (vtable.set_property_data)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &unknown_prop,
                    0,
                    core::ptr::null(),
                    size_of::<UInt32>() as UInt32,
                    (&raw const val).cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
        );

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }

    #[test]
    fn adr0152_i7_create_and_destroy_device_return_unsupported_operation() {
        let (inst, vtable) = create_driver_instance();
        let mut created_id: AudioObjectID = 0;
        assert_eq!(
            unsafe {
                (vtable.create_device)(
                    inst,
                    core::ptr::null_mut(),
                    core::ptr::null(),
                    &mut created_id,
                )
            },
            K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR
        );
        assert_eq!(
            unsafe { (vtable.destroy_device)(inst, K_VOXID_INPUT_DEVICE_ID_BASE) },
            K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR
        );
        let _ = unsafe { (vtable.release)(inst) };
    }

    #[test]
    fn adr0152_i8_icon_property_is_absent_without_bundle_resource() {
        let shm_name = format!("/voxid-t152-i8-{}", std::process::id());
        let backend = setup_shm_with_input_and_output(&shm_name);
        let (inst, vtable) = create_driver_instance();
        let mut host = default_host();
        assert_eq!(
            unsafe { (vtable.initialize)(inst, (&raw mut host).cast::<c_void>()) },
            0
        );
        unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        unsafe { poll_shm_names_once(inst) };

        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            let addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_DEVICE_PROPERTY_ICON,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            assert_eq!(unsafe { (vtable.has_property)(inst, dev_id, 0, &addr) }, 0);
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
            let mut ptr: *const c_void = core::ptr::null();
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
                        size_of::<*const c_void>() as UInt32,
                        &mut out_size,
                        (&raw mut ptr).cast::<c_void>(),
                    )
                },
                K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
            );
        }

        let _ = unsafe { (vtable.release)(inst) };
        drop(backend);
        let _ = ShmArena::unlink(&shm_name);
    }
}
