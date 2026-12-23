//! Integration tests for ADR 0148: `voxid-hal-driver` unified SHM round-trip.

#![cfg(target_os = "macos")]

use core::ffi::c_void;
use core::mem::size_of;

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend,
    SHM_ARENA_INPUT_SLOTS, ShmArena, VirtualDeviceSpec,
};
use voxid_hal_driver::macos::{
    AudioBufferList, AudioObjectID, AudioObjectPropertyAddress, AudioServerPlugInDriverInterface,
    AudioServerPlugInHostInterface, CFUUIDBytes, Float64, K_AUDIO_DEVICE_CLASS_ID,
    K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING, K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
    K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION, K_AUDIO_HARDWARE_NO_ERROR,
    K_AUDIO_OBJECT_PLUGIN_OBJECT, K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    K_AUDIO_OBJECT_PROPERTY_NAME, K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
    K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL, K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
    K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT, K_AUDIO_SERVER_PLUGIN_TYPE_UUID,
    K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE, OSStatus, UInt32,
    poll_shm_names_once, set_monitored_shm_name, voxid_hal_plugin_factory,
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

unsafe extern "C" fn mock_properties_changed(
    _host: *mut AudioServerPlugInHostInterface,
    _object_id: AudioObjectID,
    _num_addresses: UInt32,
    _addresses: *const AudioObjectPropertyAddress,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe fn read_cf_string_property(
    inst: *mut c_void,
    vtable: &AudioServerPlugInDriverInterface,
    object_id: AudioObjectID,
    selector: UInt32,
) -> String {
    let addr = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut out_size: UInt32 = 0;
    let rc_size = unsafe {
        (vtable.get_property_data_size)(
            inst,
            object_id,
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
            object_id,
            0,
            &addr,
            0,
            core::ptr::null(),
            out_size,
            &mut got_size,
            (&raw mut cf_ref).cast(),
        )
    };
    assert_eq!(rc_data, K_AUDIO_HARDWARE_NO_ERROR);
    assert!(!cf_ref.is_null());

    let mut buf = [0_i8; 256];
    let ok = unsafe { CFStringGetCString(cf_ref, buf.as_mut_ptr(), 256, 0x0800_0100) };
    unsafe { CFRelease(cf_ref) };
    assert!(ok, "CFStringGetCString must succeed");
    unsafe { core::ffi::CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

unsafe fn read_nominal_sample_rate(
    inst: *mut c_void,
    vtable: &AudioServerPlugInDriverInterface,
    object_id: AudioObjectID,
) -> f64 {
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut rate: Float64 = 0.0;
    let mut got_size: UInt32 = 0;
    let rc = unsafe {
        (vtable.get_property_data)(
            inst,
            object_id,
            0,
            &addr,
            0,
            core::ptr::null(),
            size_of::<Float64>() as UInt32,
            &mut got_size,
            (&raw mut rate).cast::<c_void>(),
        )
    };
    assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
    assert_eq!(got_size as usize, size_of::<Float64>());
    rate
}

unsafe fn read_stream_channel_count(
    inst: *mut c_void,
    vtable: &AudioServerPlugInDriverInterface,
    object_id: AudioObjectID,
    scope: UInt32,
) -> Option<u32> {
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION,
        scope,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut out_size: UInt32 = 0;
    let rc_size = unsafe {
        (vtable.get_property_data_size)(
            inst,
            object_id,
            0,
            &addr,
            0,
            core::ptr::null(),
            &mut out_size,
        )
    };
    assert_eq!(rc_size, K_AUDIO_HARDWARE_NO_ERROR);
    if (out_size as usize) < size_of::<AudioBufferList>() {
        return None;
    }

    let mut list = AudioBufferList {
        m_number_buffers: 0,
        m_buffers: [voxid_hal_driver::macos::AudioBuffer {
            m_number_channels: 0,
            m_data_byte_size: 0,
            m_data: core::ptr::null_mut(),
        }],
    };
    let mut got_size: UInt32 = 0;
    let rc_data = unsafe {
        (vtable.get_property_data)(
            inst,
            object_id,
            0,
            &addr,
            0,
            core::ptr::null(),
            size_of::<AudioBufferList>() as UInt32,
            &mut got_size,
            (&raw mut list).cast::<c_void>(),
        )
    };
    assert_eq!(rc_data, K_AUDIO_HARDWARE_NO_ERROR);
    if list.m_number_buffers == 0 {
        None
    } else {
        Some(list.m_buffers[0].m_number_channels)
    }
}

#[test]
fn adr0148_i3_a3_hal_driver_reads_virtual_devices_from_unified_shm() {
    let mut host = Box::new(AudioServerPlugInHostInterface {
        properties_changed: Some(mock_properties_changed),
        ..Default::default()
    });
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
    let shm_name = format!("/voxid-adr0148-{}", std::process::id());
    let _ = ShmArena::unlink(&shm_name);
    // Before `initialize`, which starts watching the default name.
    unsafe { set_monitored_shm_name(inst, &shm_name) };

    let init_rc = unsafe { (vtable.initialize)(inst, (&raw mut *host).cast::<c_void>()) };
    assert_eq!(init_rc, K_AUDIO_HARDWARE_NO_ERROR);

    let mut backend = MacOsShmAudioBackend::open_named(&shm_name).expect("open_named");

    unsafe {
        let _ = poll_shm_names_once(inst);
    }

    // Boundary check: with no present slots, plugin exposes 0 devices.
    let owned_addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let dev_qual = K_AUDIO_DEVICE_CLASS_ID;
    let mut empty_size: UInt32 = 999;
    let rc_empty = unsafe {
        (vtable.get_property_data_size)(
            inst,
            K_AUDIO_OBJECT_PLUGIN_OBJECT,
            0,
            &owned_addr,
            size_of::<UInt32>() as UInt32,
            (&raw const dev_qual).cast::<c_void>(),
            &mut empty_size,
        )
    };
    assert_eq!(rc_empty, K_AUDIO_HARDWARE_NO_ERROR);
    assert_eq!(
        empty_size, 0,
        "no devices should be exposed when present==false"
    );

    // Register Virtual Out 1 (48kHz, 2ch) and Virtual Mic 1 (48kHz, 2ch).
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Virtual Out 1".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(512),
            enabled: true,
        })
        .expect("add Virtual Out 1");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "Virtual Mic 1".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(512),
            enabled: true,
        })
        .expect("add Virtual Mic 1");

    unsafe {
        let _ = poll_shm_names_once(inst);
    }

    // Verify ShmDeviceNameSlot present == true and names in SHM.
    let arena = ShmArena::open_existing(&shm_name).expect("open_existing");
    let (_, in_present, in_enabled, in_name) = arena
        .device_name_slot(0)
        .expect("input slot 0")
        .read_device_meta()
        .expect("input slot meta");
    assert!(in_present);
    assert!(in_enabled);
    assert_eq!(in_name, "Virtual Mic 1");

    let (_, out_present, out_enabled, out_name) = arena
        .device_name_slot(SHM_ARENA_INPUT_SLOTS)
        .expect("output slot 0")
        .read_device_meta()
        .expect("output slot meta");
    assert!(out_present);
    assert!(out_enabled);
    assert_eq!(out_name, "Virtual Out 1");

    // Verify CoreAudio properties on the HAL driver instance.
    let mut owned_size: UInt32 = 0;
    let rc_owned_size = unsafe {
        (vtable.get_property_data_size)(
            inst,
            K_AUDIO_OBJECT_PLUGIN_OBJECT,
            0,
            &owned_addr,
            size_of::<UInt32>() as UInt32,
            (&raw const dev_qual).cast::<c_void>(),
            &mut owned_size,
        )
    };
    assert_eq!(rc_owned_size, K_AUDIO_HARDWARE_NO_ERROR);
    assert_eq!(owned_size, (2 * size_of::<AudioObjectID>()) as UInt32);

    let in_obj_id = K_VOXID_INPUT_DEVICE_ID_BASE;
    let out_obj_id = K_VOXID_OUTPUT_DEVICE_ID_BASE;

    for selector in [
        K_AUDIO_OBJECT_PROPERTY_NAME,
        K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING,
    ] {
        assert_eq!(
            unsafe { read_cf_string_property(inst, vtable, in_obj_id, selector) },
            "Virtual Mic 1"
        );
        assert_eq!(
            unsafe { read_cf_string_property(inst, vtable, out_obj_id, selector) },
            "Virtual Out 1"
        );
    }

    assert_eq!(
        unsafe { read_nominal_sample_rate(inst, vtable, in_obj_id) },
        48000.0
    );
    assert_eq!(
        unsafe { read_nominal_sample_rate(inst, vtable, out_obj_id) },
        48000.0
    );

    assert_eq!(
        unsafe {
            read_stream_channel_count(
                inst,
                vtable,
                in_obj_id,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
            )
        },
        Some(2)
    );
    assert_eq!(
        unsafe {
            read_stream_channel_count(inst, vtable, in_obj_id, K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT)
        },
        None
    );

    assert_eq!(
        unsafe {
            read_stream_channel_count(
                inst,
                vtable,
                out_obj_id,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT,
            )
        },
        Some(2)
    );
    assert_eq!(
        unsafe {
            read_stream_channel_count(
                inst,
                vtable,
                out_obj_id,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
            )
        },
        None
    );

    let _ = unsafe { (vtable.release)(inst) };
    drop(arena);
    drop(backend);
    let _ = ShmArena::unlink(&shm_name);
}
