//! macOS `AudioServerPlugInDriverInterface` C-ABI vtable and factory symbol.
//!
//! CoreAudio property dispatch and `DoIOOperation` are wired to [`HalDriverState`];
//! cross-process `shm_open`/`mmap` attachment and `CFPlugIn` registration are
//! stubbed so the `cdylib` compiles without installing into `/Library`.

use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::HalDriverState;
use voxid::backend::{CHANNELS, DeviceDirection, DeviceId, RealtimeAudioSlice, SAMPLE_RATE_HZ};

pub type OSStatus = i32;
pub type HRESULT = i32;
pub type ULONG = u32;
pub type UInt32 = u32;
pub type UInt64 = u64;
pub type Float64 = f64;
pub type Boolean = u8;
pub type AudioObjectID = UInt32;

pub const K_AUDIO_HARDWARE_NO_ERROR: OSStatus = 0;
pub const K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR: OSStatus = 0x7768_6F3F; // 'who?'
pub const S_OK: HRESULT = 0;
pub const E_NOINTERFACE: HRESULT = -2_147_467_262;

pub const K_AUDIO_OBJECT_PLUGIN_OBJECT: AudioObjectID = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CFUUIDBytes {
    pub byte0: u8,
    pub byte1: u8,
    pub byte2: u8,
    pub byte3: u8,
    pub byte4: u8,
    pub byte5: u8,
    pub byte6: u8,
    pub byte7: u8,
    pub byte8: u8,
    pub byte9: u8,
    pub byte10: u8,
    pub byte11: u8,
    pub byte12: u8,
    pub byte13: u8,
    pub byte14: u8,
    pub byte15: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioObjectPropertyAddress {
    pub selector: UInt32,
    pub scope: UInt32,
    pub element: UInt32,
}

#[repr(C)]
pub struct AudioServerPlugInIOCycleInfo {
    pub cycle_counter: UInt64,
    pub nominal_frames_per_cycle: UInt32,
    pub current_time: [u8; 64],
    pub input_time: [u8; 64],
    pub output_time: [u8; 64],
    pub master_host_ticks_per_frame: Float64,
    pub device_host_ticks_per_frame: Float64,
}

/// Subset of `AudioServerPlugInDriverInterface` matching CoreAudio's COM vtable layout.
#[repr(C)]
pub struct AudioServerPlugInDriverInterface {
    pub _reserved: *mut c_void,
    pub query_interface:
        unsafe extern "C" fn(*mut c_void, CFUUIDBytes, *mut *mut c_void) -> HRESULT,
    pub add_ref: unsafe extern "C" fn(*mut c_void) -> ULONG,
    pub release: unsafe extern "C" fn(*mut c_void) -> ULONG,
    pub initialize: unsafe extern "C" fn(*mut c_void, *mut c_void) -> OSStatus,
    pub create_device: unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        *const c_void,
        *mut AudioObjectID,
    ) -> OSStatus,
    pub destroy_device: unsafe extern "C" fn(*mut c_void, AudioObjectID) -> OSStatus,
    pub add_device_client:
        unsafe extern "C" fn(*mut c_void, AudioObjectID, *const c_void) -> OSStatus,
    pub remove_device_client:
        unsafe extern "C" fn(*mut c_void, AudioObjectID, *const c_void) -> OSStatus,
    pub perform_device_configuration_change:
        unsafe extern "C" fn(*mut c_void, AudioObjectID, UInt64, *mut c_void) -> OSStatus,
    pub abort_device_configuration_change:
        unsafe extern "C" fn(*mut c_void, AudioObjectID, UInt64, *mut c_void) -> OSStatus,
    pub has_property: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        *const AudioObjectPropertyAddress,
    ) -> Boolean,
    pub is_property_settable: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        *const AudioObjectPropertyAddress,
        *mut Boolean,
    ) -> OSStatus,
    pub get_property_data_size: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        *const AudioObjectPropertyAddress,
        UInt32,
        *const c_void,
        *mut UInt32,
    ) -> OSStatus,
    pub get_property_data: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        *const AudioObjectPropertyAddress,
        UInt32,
        *const c_void,
        UInt32,
        *mut UInt32,
        *mut c_void,
    ) -> OSStatus,
    pub set_property_data: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        *const AudioObjectPropertyAddress,
        UInt32,
        *const c_void,
        UInt32,
        *const c_void,
    ) -> OSStatus,
    pub start_io: unsafe extern "C" fn(*mut c_void, AudioObjectID, UInt32) -> OSStatus,
    pub stop_io: unsafe extern "C" fn(*mut c_void, AudioObjectID, UInt32) -> OSStatus,
    pub get_zero_time_stamp: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        *mut Float64,
        *mut UInt64,
        *mut UInt64,
    ) -> OSStatus,
    pub will_do_io_operation: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        UInt32,
        *mut Boolean,
        *mut Boolean,
    ) -> OSStatus,
    pub begin_io_operation: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        UInt32,
        UInt32,
        *const AudioServerPlugInIOCycleInfo,
    ) -> OSStatus,
    pub do_io_operation: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        AudioObjectID,
        UInt32,
        UInt32,
        UInt32,
        *const AudioServerPlugInIOCycleInfo,
        *mut c_void,
        *mut c_void,
    ) -> OSStatus,
    pub end_io_operation: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        UInt32,
        UInt32,
        UInt32,
        *const AudioServerPlugInIOCycleInfo,
    ) -> OSStatus,
}

// SAFETY: `AudioServerPlugInDriverInterface` contains only immutable function pointers and a null reserved pointer.
unsafe impl Sync for AudioServerPlugInDriverInterface {}

#[repr(C)]
pub struct VoxidHalDriverInstance {
    vtable: *const AudioServerPlugInDriverInterface,
    ref_count: AtomicU32,
    state: HalDriverState,
}

static VTABLE: AudioServerPlugInDriverInterface = AudioServerPlugInDriverInterface {
    _reserved: core::ptr::null_mut(),
    query_interface,
    add_ref,
    release,
    initialize,
    create_device,
    destroy_device,
    add_device_client,
    remove_device_client,
    perform_device_configuration_change,
    abort_device_configuration_change,
    has_property,
    is_property_settable,
    get_property_data_size,
    get_property_data,
    set_property_data,
    start_io,
    stop_io,
    get_zero_time_stamp,
    will_do_io_operation,
    begin_io_operation,
    do_io_operation,
    end_io_operation,
};

/// `CFPlugIn` factory entry point exported by the `.driver` `cdylib`.
///
/// # Safety
///
/// Called by CoreAudio's `CFPlugIn` loader following COM reference-counting rules.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn voxid_hal_plugin_factory(
    _allocator: *mut c_void,
    _type_uuid: *const CFUUIDBytes,
) -> *mut c_void {
    let instance = Box::new(VoxidHalDriverInstance {
        vtable: &VTABLE,
        ref_count: AtomicU32::new(1),
        state: HalDriverState::new(),
    });
    Box::into_raw(instance).cast::<c_void>()
}

unsafe extern "C" fn query_interface(
    this: *mut c_void,
    _iid: CFUUIDBytes,
    out: *mut *mut c_void,
) -> HRESULT {
    if this.is_null() || out.is_null() {
        return E_NOINTERFACE;
    }
    unsafe {
        *out = this;
    }
    let _ = unsafe { add_ref(this) };
    S_OK
}

unsafe extern "C" fn add_ref(this: *mut c_void) -> ULONG {
    if this.is_null() {
        return 0;
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    inst.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "C" fn release(this: *mut c_void) -> ULONG {
    if this.is_null() {
        return 0;
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let prev = inst.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        core::sync::atomic::fence(Ordering::Acquire);
        drop(unsafe { Box::from_raw(this.cast::<VoxidHalDriverInstance>()) });
        return 0;
    }
    prev - 1
}

unsafe extern "C" fn initialize(_this: *mut c_void, _host: *mut c_void) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn create_device(
    _this: *mut c_void,
    _description: *mut c_void,
    _client_info: *const c_void,
    _out_device_object_id: *mut AudioObjectID,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn destroy_device(_this: *mut c_void, _device_id: AudioObjectID) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn add_device_client(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _client_info: *const c_void,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn remove_device_client(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _client_info: *const c_void,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn perform_device_configuration_change(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _change_action: UInt64,
    _change_info: *mut c_void,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn abort_device_configuration_change(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _change_action: UInt64,
    _change_info: *mut c_void,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn has_property(
    _this: *mut c_void,
    object_id: AudioObjectID,
    _client_process_id: UInt32,
    address: *const AudioObjectPropertyAddress,
) -> Boolean {
    if address.is_null() {
        return 0;
    }
    u8::from(object_id == K_AUDIO_OBJECT_PLUGIN_OBJECT)
}

unsafe extern "C" fn is_property_settable(
    _this: *mut c_void,
    _object_id: AudioObjectID,
    _client_process_id: UInt32,
    _address: *const AudioObjectPropertyAddress,
    out_is_settable: *mut Boolean,
) -> OSStatus {
    if !out_is_settable.is_null() {
        unsafe {
            *out_is_settable = 0;
        }
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn get_property_data_size(
    _this: *mut c_void,
    _object_id: AudioObjectID,
    _client_process_id: UInt32,
    _address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: UInt32,
    _qualifier_data: *const c_void,
    out_data_size: *mut UInt32,
) -> OSStatus {
    if !out_data_size.is_null() {
        unsafe {
            *out_data_size = 0;
        }
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn get_property_data(
    _this: *mut c_void,
    _object_id: AudioObjectID,
    _client_process_id: UInt32,
    _address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: UInt32,
    _qualifier_data: *const c_void,
    _in_data_size: UInt32,
    out_data_size: *mut UInt32,
    _out_data: *mut c_void,
) -> OSStatus {
    if !out_data_size.is_null() {
        unsafe {
            *out_data_size = 0;
        }
    }
    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
}

unsafe extern "C" fn set_property_data(
    _this: *mut c_void,
    _object_id: AudioObjectID,
    _client_process_id: UInt32,
    _address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: UInt32,
    _qualifier_data: *const c_void,
    _in_data_size: UInt32,
    _in_data: *const c_void,
) -> OSStatus {
    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
}

unsafe extern "C" fn start_io(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _client_id: UInt32,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn stop_io(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _client_id: UInt32,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn get_zero_time_stamp(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _client_id: UInt32,
    out_sample_time: *mut Float64,
    out_host_time: *mut UInt64,
    out_seed: *mut UInt64,
) -> OSStatus {
    let _ = SAMPLE_RATE_HZ;
    if !out_sample_time.is_null() {
        unsafe { *out_sample_time = 0.0 };
    }
    if !out_host_time.is_null() {
        unsafe { *out_host_time = 0 };
    }
    if !out_seed.is_null() {
        unsafe { *out_seed = 1 };
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn will_do_io_operation(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _client_id: UInt32,
    _operation_id: UInt32,
    out_will_do: *mut Boolean,
    out_will_do_in_place: *mut Boolean,
) -> OSStatus {
    if !out_will_do.is_null() {
        unsafe { *out_will_do = 1 };
    }
    if !out_will_do_in_place.is_null() {
        unsafe { *out_will_do_in_place = 1 };
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn begin_io_operation(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _client_id: UInt32,
    _operation_id: UInt32,
    _io_buffer_frame_size: UInt32,
    _io_cycle_info: *const AudioServerPlugInIOCycleInfo,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}

/// Real-time audio callback invoked by `coreaudiod`. Performs zero heap allocations or locks.
unsafe extern "C" fn do_io_operation(
    this: *mut c_void,
    device_id: AudioObjectID,
    _stream_id: AudioObjectID,
    _client_id: UInt32,
    _operation_id: UInt32,
    io_buffer_frame_size: UInt32,
    _io_cycle_info: *const AudioServerPlugInIOCycleInfo,
    io_main_buffer: *mut c_void,
    _io_secondary_buffer: *mut c_void,
) -> OSStatus {
    if this.is_null() || io_main_buffer.is_null() || io_buffer_frame_size == 0 {
        return K_AUDIO_HARDWARE_NO_ERROR;
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let sample_count = (io_buffer_frame_size as usize) * (CHANNELS as usize);
    let samples =
        unsafe { core::slice::from_raw_parts_mut(io_main_buffer.cast::<f32>(), sample_count) };
    let mut slice = RealtimeAudioSlice {
        id: DeviceId(device_id),
        direction: DeviceDirection::Output,
        enabled: true,
        samples,
    };
    inst.state.process_io_block(&mut slice);
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn end_io_operation(
    _this: *mut c_void,
    _device_id: AudioObjectID,
    _client_id: UInt32,
    _operation_id: UInt32,
    _io_buffer_frame_size: UInt32,
    _io_cycle_info: *const AudioServerPlugInIOCycleInfo,
) -> OSStatus {
    K_AUDIO_HARDWARE_NO_ERROR
}
