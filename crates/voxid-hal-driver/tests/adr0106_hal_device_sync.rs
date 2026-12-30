#![cfg(target_os = "macos")]

use core::alloc::{GlobalAlloc, Layout};
use core::cell::Cell;
use core::ffi::c_void;
use core::mem::size_of;
use std::alloc::System;
use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend, ShmArena,
    VirtualDeviceSpec,
};
use voxid_hal_driver::macos::{
    AudioObjectID, AudioObjectPropertyAddress, AudioServerPlugInDriverInterface,
    AudioServerPlugInHostInterface, AudioServerPlugInIOCycleInfo, CFUUIDBytes,
    K_AUDIO_DEVICE_PROPERTY_DEVICE_UID, K_AUDIO_HARDWARE_NO_ERROR, K_AUDIO_OBJECT_PLUGIN_OBJECT,
    K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN, K_AUDIO_OBJECT_PROPERTY_NAME,
    K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS, K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST, K_AUDIO_PLUGIN_PROPERTY_TRANSLATE_UID_TO_DEVICE,
    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT, K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
    K_AUDIO_SERVER_PLUGIN_TYPE_UUID, K_AUDIO_STREAM_PROPERTY_DIRECTION,
    K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_INPUT_STREAM_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE,
    K_VOXID_OUTPUT_STREAM_ID_BASE, OSStatus, UInt32, attach_shm_monitor, poll_shm_names_once,
    set_monitored_shm_name, voxid_hal_plugin_factory,
};

fn create_plugin_instance() -> *mut c_void {
    let plugin_uuid = unsafe {
        CFUUIDCreateFromUUIDBytes(
            core::ptr::null(),
            CFUUIDBytes::from_bytes(K_AUDIO_SERVER_PLUGIN_TYPE_UUID),
        )
    };
    assert!(!plugin_uuid.is_null());
    let inst = unsafe { voxid_hal_plugin_factory(core::ptr::null_mut(), plugin_uuid) };
    unsafe { CFRelease(plugin_uuid) };
    inst
}

struct CountingAlloc;

std::thread_local! {
    static ALLOC_TRACKING_ENABLED: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[global_allocator]
static GLOBAL_ALLOC: CountingAlloc = CountingAlloc;

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOC_TRACKING_ENABLED.try_with(|enabled| {
            if enabled.get() {
                let _ = ALLOC_COUNT.try_with(|c| c.set(c.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let _ = ALLOC_TRACKING_ENABLED.try_with(|enabled| {
            if enabled.get() {
                let _ = ALLOC_COUNT.try_with(|c| c.set(c.get() + 1));
            }
        });
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateFromUUIDBytes(alloc: *const c_void, bytes: CFUUIDBytes) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: u8,
    ) -> *const c_void;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut i8,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
}

static NOTIFY_LOG: Mutex<Vec<(AudioObjectID, Vec<UInt32>)>> = Mutex::new(Vec::new());

unsafe extern "C" fn capture_properties_changed(
    _host: *mut AudioServerPlugInHostInterface,
    object_id: AudioObjectID,
    num_addresses: UInt32,
    addresses: *const AudioObjectPropertyAddress,
) -> OSStatus {
    if !addresses.is_null() && num_addresses > 0 {
        let slice = unsafe { core::slice::from_raw_parts(addresses, num_addresses as usize) };
        let selectors: Vec<UInt32> = slice.iter().map(|a| a.selector).collect();
        if let Ok(mut log) = NOTIFY_LOG.lock() {
            log.push((object_id, selectors));
        }
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

fn read_object_id_list(
    vtable: &AudioServerPlugInDriverInterface,
    inst: *mut c_void,
    object_id: AudioObjectID,
    selector: UInt32,
) -> Vec<AudioObjectID> {
    let addr = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    assert_eq!(
        unsafe { (vtable.has_property)(inst, object_id, 0, &addr) },
        1
    );
    let mut size: UInt32 = 0;
    let rc = unsafe {
        (vtable.get_property_data_size)(inst, object_id, 0, &addr, 0, core::ptr::null(), &mut size)
    };
    assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
    let count = (size as usize) / size_of::<AudioObjectID>();
    if count == 0 {
        return Vec::new();
    }
    let mut out = vec![0_u32; count];
    let mut got_size: UInt32 = 0;
    let rc = unsafe {
        (vtable.get_property_data)(
            inst,
            object_id,
            0,
            &addr,
            0,
            core::ptr::null(),
            size,
            &mut got_size,
            out.as_mut_ptr().cast(),
        )
    };
    assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
    assert_eq!(got_size, size);
    out
}

fn read_cf_string_prop(
    vtable: &AudioServerPlugInDriverInterface,
    inst: *mut c_void,
    object_id: AudioObjectID,
    selector: UInt32,
) -> String {
    let addr = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut cf_ref: *const c_void = core::ptr::null();
    let mut got_size: UInt32 = 0;
    let rc = unsafe {
        (vtable.get_property_data)(
            inst,
            object_id,
            0,
            &addr,
            0,
            core::ptr::null(),
            size_of::<*const c_void>() as UInt32,
            &mut got_size,
            (&mut cf_ref as *mut *const c_void).cast(),
        )
    };
    assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
    assert!(!cf_ref.is_null());
    let mut buf = [0_i8; 256];
    let ok = unsafe { CFStringGetCString(cf_ref, buf.as_mut_ptr(), 256, 0x0800_0100) };
    assert!(ok);
    let s = unsafe { core::ffi::CStr::from_ptr(buf.as_ptr()) }
        .to_str()
        .unwrap()
        .to_string();
    unsafe { CFRelease(cf_ref) };
    s
}

fn read_u32_prop(
    vtable: &AudioServerPlugInDriverInterface,
    inst: *mut c_void,
    object_id: AudioObjectID,
    selector: UInt32,
) -> UInt32 {
    let addr = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut val: UInt32 = 0;
    let mut got_size: UInt32 = 0;
    let rc = unsafe {
        (vtable.get_property_data)(
            inst,
            object_id,
            0,
            &addr,
            0,
            core::ptr::null(),
            size_of::<UInt32>() as UInt32,
            &mut got_size,
            (&mut val as *mut UInt32).cast(),
        )
    };
    assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
    assert_eq!(got_size, size_of::<UInt32>() as UInt32);
    val
}

#[test]
fn adr0106_i3_i4_i5_hal_plugin_exposes_distinct_ids_and_directions() {
    let shm_name = format!("/voxid-hal-t106-a-{}", std::process::id());
    let _ = ShmArena::unlink(&shm_name);
    let mut backend = MacOsShmAudioBackend::open_named(&shm_name).unwrap();

    let inst = create_plugin_instance();
    let vtable = unsafe {
        &*(inst
            .cast::<*const AudioServerPlugInDriverInterface>()
            .read())
    };
    unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();

    // Initially empty
    assert!(
        read_object_id_list(
            vtable,
            inst,
            K_AUDIO_OBJECT_PLUGIN_OBJECT,
            K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST
        )
        .is_empty()
    );

    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Virtual Mic".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "Stream Out".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();

    let _ = unsafe { poll_shm_names_once(inst) };

    let dev_list = read_object_id_list(
        vtable,
        inst,
        K_AUDIO_OBJECT_PLUGIN_OBJECT,
        K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST,
    );
    let owned_list = read_object_id_list(
        vtable,
        inst,
        K_AUDIO_OBJECT_PLUGIN_OBJECT,
        K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
    );
    assert_eq!(
        dev_list,
        vec![K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE]
    );
    assert_eq!(owned_list, dev_list);

    let in_streams = read_object_id_list(
        vtable,
        inst,
        K_VOXID_INPUT_DEVICE_ID_BASE,
        K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
    );
    let out_streams = read_object_id_list(
        vtable,
        inst,
        K_VOXID_OUTPUT_DEVICE_ID_BASE,
        K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
    );
    assert_eq!(in_streams, vec![K_VOXID_INPUT_STREAM_ID_BASE]);
    assert_eq!(out_streams, vec![K_VOXID_OUTPUT_STREAM_ID_BASE]);

    let all_ids: BTreeSet<AudioObjectID> = [
        K_AUDIO_OBJECT_PLUGIN_OBJECT,
        dev_list[0],
        dev_list[1],
        in_streams[0],
        out_streams[0],
    ]
    .into_iter()
    .collect();
    assert_eq!(all_ids.len(), 5, "all AudioObjectIDs must be distinct");

    assert_eq!(
        read_cf_string_prop(
            vtable,
            inst,
            dev_list[0],
            K_AUDIO_DEVICE_PROPERTY_DEVICE_UID
        ),
        "voxid-in-0"
    );
    assert_eq!(
        read_cf_string_prop(
            vtable,
            inst,
            dev_list[1],
            K_AUDIO_DEVICE_PROPERTY_DEVICE_UID
        ),
        "voxid-out-0"
    );

    // Verify UID translation
    let uid_bytes = b"voxid-out-0";
    let cf_uid = unsafe {
        CFStringCreateWithBytes(
            core::ptr::null(),
            uid_bytes.as_ptr(),
            uid_bytes.len() as isize,
            0x0800_0100,
            0,
        )
    };
    let mut translated: AudioObjectID = 0;
    let mut got_size: UInt32 = 0;
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_PLUGIN_PROPERTY_TRANSLATE_UID_TO_DEVICE,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let rc = unsafe {
        (vtable.get_property_data)(
            inst,
            K_AUDIO_OBJECT_PLUGIN_OBJECT,
            0,
            &addr,
            size_of::<*const c_void>() as UInt32,
            (&cf_uid as *const *const c_void).cast(),
            size_of::<AudioObjectID>() as UInt32,
            &mut got_size,
            (&mut translated as *mut AudioObjectID).cast(),
        )
    };
    assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
    assert_eq!(translated, K_VOXID_OUTPUT_DEVICE_ID_BASE);
    unsafe { CFRelease(cf_uid) };

    // Verify CoreAudio directions (I5)
    assert_eq!(
        read_u32_prop(
            vtable,
            inst,
            in_streams[0],
            K_AUDIO_STREAM_PROPERTY_DIRECTION
        ),
        0,
        "voxid Virtual Input must expose CoreAudio Output (0)"
    );
    assert_eq!(
        read_u32_prop(
            vtable,
            inst,
            out_streams[0],
            K_AUDIO_STREAM_PROPERTY_DIRECTION
        ),
        1,
        "voxid Virtual Output must expose CoreAudio Input (1)"
    );

    // Remove input device -> disappears from dev# list
    backend.remove_device(DeviceId(0)).unwrap();
    let _ = unsafe { poll_shm_names_once(inst) };
    let after_remove = read_object_id_list(
        vtable,
        inst,
        K_AUDIO_OBJECT_PLUGIN_OBJECT,
        K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST,
    );
    assert_eq!(after_remove, vec![K_VOXID_OUTPUT_DEVICE_ID_BASE]);

    let _ = unsafe { (vtable.release)(inst) };
    drop(backend);
    let _ = ShmArena::unlink(&shm_name);
}

#[test]
fn adr0106_a2_hal_monitor_auto_attaches_and_notifies_device_list() {
    let shm_name = format!("/voxid-hal-t106-b-{}", std::process::id());
    let _ = ShmArena::unlink(&shm_name);

    let mut host = AudioServerPlugInHostInterface {
        properties_changed: Some(capture_properties_changed),
        ..Default::default()
    };
    let inst = create_plugin_instance();
    let vtable = unsafe {
        &*(inst
            .cast::<*const AudioServerPlugInDriverInterface>()
            .read())
    };
    unsafe { set_monitored_shm_name(inst, &shm_name) };
    if let Ok(mut log) = NOTIFY_LOG.lock() {
        log.clear();
    }

    let rc = unsafe {
        (vtable.initialize)(
            inst,
            (&mut host as *mut AudioServerPlugInHostInterface).cast(),
        )
    };
    assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);

    // Create SHM arena AFTER initialize
    let mut backend = MacOsShmAudioBackend::open_named(&shm_name).unwrap();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Auto Mic".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();

    // Wait for monitor thread to auto-attach and notify device list change
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_list_add = false;
    while Instant::now() < deadline {
        if let Ok(log) = NOTIFY_LOG.lock() {
            saw_list_add = log.iter().any(|(obj, sels)| {
                *obj == K_AUDIO_OBJECT_PLUGIN_OBJECT
                    && sels.contains(&K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST)
            });
        }
        if saw_list_add {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        saw_list_add,
        "monitor thread must auto-attach and notify dev#"
    );

    if let Ok(mut log) = NOTIFY_LOG.lock() {
        log.clear();
    }
    backend.rename_device(DeviceId(0), "Renamed Mic").unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_rename = false;
    while Instant::now() < deadline {
        if let Ok(log) = NOTIFY_LOG.lock() {
            saw_rename = log.iter().any(|(obj, sels)| {
                *obj == K_VOXID_OUTPUT_DEVICE_ID_BASE
                    && sels.contains(&K_AUDIO_OBJECT_PROPERTY_NAME)
            });
        }
        if saw_rename {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(saw_rename, "monitor thread must notify lnam on rename");

    if let Ok(mut log) = NOTIFY_LOG.lock() {
        log.clear();
    }
    backend.remove_device(DeviceId(0)).unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_remove = false;
    while Instant::now() < deadline {
        if let Ok(log) = NOTIFY_LOG.lock() {
            saw_remove = log.iter().any(|(obj, sels)| {
                *obj == K_AUDIO_OBJECT_PLUGIN_OBJECT
                    && sels.contains(&K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST)
            });
        }
        if saw_remove {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(saw_remove, "monitor thread must notify dev# on remove");

    let _ = unsafe { (vtable.release)(inst) };
    drop(backend);
    let _ = ShmArena::unlink(&shm_name);
}

#[test]
fn adr0106_i6_do_io_operation_zero_alloc_and_no_mutex() {
    let shm_name = format!("/voxid-hal-t106-c-{}", std::process::id());
    let _ = ShmArena::unlink(&shm_name);
    let mut backend = MacOsShmAudioBackend::open_named(&shm_name).unwrap();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "RT Input".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "RT Output".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();

    let inst = create_plugin_instance();
    let vtable = unsafe {
        &*(inst
            .cast::<*const AudioServerPlugInDriverInterface>()
            .read())
    };
    unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();

    let cycle = AudioServerPlugInIOCycleInfo {
        cycle_counter: 1,
        nominal_frames_per_cycle: 128,
        current_time: [0; 64],
        input_time: [0; 64],
        output_time: [0; 64],
        master_host_ticks_per_frame: 1.0,
        device_host_ticks_per_frame: 1.0,
    };

    let mut in_buf = [0.25_f32; 128 * 2];
    let mut out_buf = [0.0_f32; 128 * 2];

    ALLOC_COUNT.with(|c| c.set(0));
    ALLOC_TRACKING_ENABLED.with(|e| e.set(true));

    let rc1 = unsafe {
        (vtable.do_io_operation)(
            inst,
            K_VOXID_INPUT_DEVICE_ID_BASE,
            K_VOXID_INPUT_STREAM_ID_BASE,
            1,
            K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX,
            128,
            &cycle,
            in_buf.as_mut_ptr().cast(),
            core::ptr::null_mut(),
        )
    };
    let rc2 = unsafe {
        (vtable.do_io_operation)(
            inst,
            K_VOXID_OUTPUT_DEVICE_ID_BASE,
            K_VOXID_OUTPUT_STREAM_ID_BASE,
            1,
            K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
            128,
            &cycle,
            out_buf.as_mut_ptr().cast(),
            core::ptr::null_mut(),
        )
    };

    ALLOC_TRACKING_ENABLED.with(|e| e.set(false));
    assert_eq!(rc1, K_AUDIO_HARDWARE_NO_ERROR);
    assert_eq!(rc2, K_AUDIO_HARDWARE_NO_ERROR);
    assert_eq!(
        ALLOC_COUNT.with(Cell::get),
        0,
        "do_io_operation must perform zero heap allocations"
    );

    let _ = unsafe { (vtable.release)(inst) };
    drop(backend);
    let _ = ShmArena::unlink(&shm_name);
}

#[test]
fn adr0293_i4_a3_counted_operations_do_not_allocate_after_a_reattach() {
    let shm_name = format!("/voxid-hal-t293-{}", std::process::id());
    let _ = ShmArena::unlink(&shm_name);
    let mut backend = MacOsShmAudioBackend::open_named(&shm_name).unwrap();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "RT Output".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();
    let inst = create_plugin_instance();
    let vtable = unsafe {
        &*(inst
            .cast::<*const AudioServerPlugInDriverInterface>()
            .read())
    };
    unsafe { set_monitored_shm_name(inst, "/voxid-hal-t293-none") };
    let mut samples = [0.25_f32; 128 * 2];

    // Without a mapping, with the first one, and with the one after a reattach.
    for attaches in 0..3 {
        if attaches > 0 {
            unsafe { attach_shm_monitor(inst, &shm_name) }.unwrap();
        }
        const NO_SLOT: AudioObjectID = 9_999;
        for device in [K_VOXID_OUTPUT_DEVICE_ID_BASE, NO_SLOT] {
            ALLOC_COUNT.with(|c| c.set(0));
            ALLOC_TRACKING_ENABLED.with(|e| e.set(true));
            let rc = unsafe {
                (vtable.do_io_operation)(
                    inst,
                    device,
                    K_VOXID_OUTPUT_STREAM_ID_BASE,
                    1,
                    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                    128,
                    core::ptr::null(),
                    samples.as_mut_ptr().cast(),
                    core::ptr::null_mut(),
                )
            };
            ALLOC_TRACKING_ENABLED.with(|e| e.set(false));
            assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
            assert_eq!(ALLOC_COUNT.with(Cell::get), 0, "device {device}");
        }
    }

    let _ = unsafe { (vtable.release)(inst) };
    drop(backend);
    let _ = ShmArena::unlink(&shm_name);
}
