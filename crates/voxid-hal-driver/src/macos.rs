//! macOS `AudioServerPlugInDriverInterface` C-ABI vtable and factory symbol.
//!
//! CoreAudio property dispatch and `DoIOOperation` are wired to [`HalDriverState`];
//! cross-process `shm_open`/`mmap` attachment and `CFPlugIn` registration are
//! stubbed so the `cdylib` compiles without installing into `/Library`.

use core::ffi::c_void;
use core::mem::size_of;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::HalDriverState;
use voxid::backend::{
    CHANNELS, DeviceDirection, DeviceId, RealtimeAudioSlice, SAMPLE_RATE_HZ, SHM_ARENA_INPUT_SLOTS,
    SHM_ARENA_MAGIC, SHM_ARENA_TOTAL_SLOTS, SHM_DEVICE_NAME_MAX_BYTES, ShmArena,
    truncate_utf8_bytes,
};
use voxid::driver::SHM_PROTOCOL_VERSION;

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
pub const K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR: OSStatus = 0x2173_697A; // '!siz'
pub const S_OK: HRESULT = 0;
pub const E_NOINTERFACE: HRESULT = -2_147_467_262;

pub const K_AUDIO_OBJECT_PLUGIN_OBJECT: AudioObjectID = 1;
pub const K_AUDIO_OBJECT_PROPERTY_NAME: UInt32 = u32::from_be_bytes(*b"lnam");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING: UInt32 = u32::from_be_bytes(*b"lnam");
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: UInt32 = u32::from_be_bytes(*b"glob");
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD: UInt32 = u32::from_be_bytes(*b"****");
pub const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: UInt32 = 0;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: Boolean,
    ) -> *const c_void;
}

/// Host callback table passed to `AudioServerPlugInDriverInterface::initialize`.
#[repr(C)]
pub struct AudioServerPlugInHostInterface {
    pub properties_changed: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            AudioObjectID,
            UInt32,
            *const AudioObjectPropertyAddress,
        ) -> OSStatus,
    >,
}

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

struct HalNonRtMetadata {
    display_names: BTreeMap<AudioObjectID, String>,
    shm_arena: Option<ShmArena>,
    observed_generations: [u64; SHM_ARENA_TOTAL_SLOTS],
}

impl HalNonRtMetadata {
    fn new() -> Self {
        Self {
            display_names: BTreeMap::new(),
            shm_arena: None,
            observed_generations: [0; SHM_ARENA_TOTAL_SLOTS],
        }
    }

    fn poll_shm_updates(&mut self) -> Vec<AudioObjectID> {
        let Some(arena) = &self.shm_arena else {
            return Vec::new();
        };
        let hdr = arena.header();
        if hdr.magic != SHM_ARENA_MAGIC || hdr.protocol_version != SHM_PROTOCOL_VERSION {
            return Vec::new();
        }
        let mut changed = Vec::new();
        for (idx, observed) in self.observed_generations.iter_mut().enumerate() {
            let Some(slot) = arena.device_name_slot(idx) else {
                continue;
            };
            if let Some((generation, name)) = slot.read_name()
                && generation != *observed
            {
                *observed = generation;
                let object_id = if idx < SHM_ARENA_INPUT_SLOTS {
                    (idx as AudioObjectID) + 1
                } else {
                    ((idx - SHM_ARENA_INPUT_SLOTS) as AudioObjectID) + 1001
                };
                self.display_names.insert(object_id, name);
                changed.push(object_id);
            }
        }
        changed
    }
}

#[repr(C)]
pub struct VoxidHalDriverInstance {
    vtable: *const AudioServerPlugInDriverInterface,
    ref_count: AtomicU32,
    state: HalDriverState,
    host: AtomicPtr<AudioServerPlugInHostInterface>,
    non_rt: Mutex<HalNonRtMetadata>,
    stop_monitor: Arc<AtomicBool>,
    monitor_thread: Mutex<Option<JoinHandle<()>>>,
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
        host: AtomicPtr::new(core::ptr::null_mut()),
        non_rt: Mutex::new(HalNonRtMetadata::new()),
        stop_monitor: Arc::new(AtomicBool::new(false)),
        monitor_thread: Mutex::new(None),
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
        inst.stop_monitor.store(true, Ordering::Release);
        if let Ok(mut guard) = inst.monitor_thread.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
        drop(unsafe { Box::from_raw(this.cast::<VoxidHalDriverInstance>()) });
        return 0;
    }
    prev - 1
}

fn is_name_property(address: &AudioObjectPropertyAddress) -> bool {
    let selector_ok = address.selector == K_AUDIO_OBJECT_PROPERTY_NAME
        || address.selector == K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING;
    let scope_ok = address.scope == K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL
        || address.scope == K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD;
    selector_ok && scope_ok && address.element == K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN
}

fn notify_properties_changed(host: *mut AudioServerPlugInHostInterface, object_id: AudioObjectID) {
    if host.is_null() {
        return;
    }
    let addresses = [
        AudioObjectPropertyAddress {
            selector: K_AUDIO_OBJECT_PROPERTY_NAME,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        },
        AudioObjectPropertyAddress {
            selector: K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        },
    ];
    // SAFETY: `host` was provided by CoreAudio in `initialize` and checked non-null.
    if let Some(cb) = unsafe { (*host).properties_changed } {
        unsafe {
            let _ = cb(
                host,
                object_id,
                addresses.len() as UInt32,
                addresses.as_ptr(),
            );
        }
    }
}

/// Attaches a shared-memory arena to the HAL driver's non-realtime metadata monitor.
///
/// # Safety
///
/// `this` must be a valid pointer returned by [`voxid_hal_plugin_factory`].
pub unsafe fn attach_shm_monitor(
    this: *mut c_void,
    shm_name: &str,
) -> Result<(), voxid::backend::AudioBackendError> {
    if this.is_null() {
        return Err(voxid::backend::AudioBackendError::BackendUnavailable(
            "null driver instance".to_string(),
        ));
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let arena = ShmArena::open_existing(shm_name)?;
    let changed = {
        let mut guard = inst.non_rt.lock().map_err(|_| {
            voxid::backend::AudioBackendError::IpcError("non_rt lock poisoned".to_string())
        })?;
        guard.shm_arena = Some(arena);
        guard.observed_generations = [0; SHM_ARENA_TOTAL_SLOTS];
        guard.poll_shm_updates()
    };
    let host = inst.host.load(Ordering::Acquire);
    for object_id in changed {
        notify_properties_changed(host, object_id);
    }
    Ok(())
}

/// Polls the attached SHM arena once from a non-realtime context and emits `PropertiesChanged`.
///
/// # Safety
///
/// `this` must be a valid pointer returned by [`voxid_hal_plugin_factory`].
pub unsafe fn poll_shm_names_once(this: *mut c_void) -> Vec<AudioObjectID> {
    if this.is_null() {
        return Vec::new();
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let changed = match inst.non_rt.lock() {
        Ok(mut guard) => guard.poll_shm_updates(),
        Err(_) => Vec::new(),
    };
    let host = inst.host.load(Ordering::Acquire);
    for &object_id in &changed {
        notify_properties_changed(host, object_id);
    }
    changed
}

/// Updates the cached display name for `object_id` and notifies CoreAudio on non-realtime threads.
///
/// # Safety
///
/// `this` must be a valid pointer returned by [`voxid_hal_plugin_factory`].
pub unsafe fn set_object_display_name(this: *mut c_void, object_id: AudioObjectID, name: &str) {
    if this.is_null() {
        return;
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let safe = truncate_utf8_bytes(name.trim(), SHM_DEVICE_NAME_MAX_BYTES).to_string();
    if let Ok(mut guard) = inst.non_rt.lock() {
        guard.display_names.insert(object_id, safe);
    }
    let host = inst.host.load(Ordering::Acquire);
    notify_properties_changed(host, object_id);
}

unsafe extern "C" fn initialize(this: *mut c_void, host: *mut c_void) -> OSStatus {
    if this.is_null() {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    inst.host.store(
        host.cast::<AudioServerPlugInHostInterface>(),
        Ordering::Release,
    );
    inst.stop_monitor.store(false, Ordering::Release);

    if let Ok(mut guard) = inst.monitor_thread.lock()
        && guard.is_none()
        && !host.is_null()
    {
        let inst_addr = this as usize;
        let stop = Arc::clone(&inst.stop_monitor);
        if let Ok(handle) = std::thread::Builder::new()
            .name("voxid-hal-name-monitor".to_string())
            .spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let _ = unsafe { poll_shm_names_once(inst_addr as *mut c_void) };
                    std::thread::sleep(Duration::from_millis(50));
                }
            })
        {
            *guard = Some(handle);
        }
    }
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
    this: *mut c_void,
    object_id: AudioObjectID,
    _client_process_id: UInt32,
    address: *const AudioObjectPropertyAddress,
) -> Boolean {
    if address.is_null() {
        return 0;
    }
    let addr = unsafe { &*address };
    if is_name_property(addr) {
        if object_id == K_AUDIO_OBJECT_PLUGIN_OBJECT {
            return 1;
        }
        if !this.is_null() {
            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
            if let Ok(guard) = inst.non_rt.lock()
                && guard.display_names.contains_key(&object_id)
            {
                return 1;
            }
        }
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
    this: *mut c_void,
    object_id: AudioObjectID,
    _client_process_id: UInt32,
    address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: UInt32,
    _qualifier_data: *const c_void,
    out_data_size: *mut UInt32,
) -> OSStatus {
    if address.is_null() || out_data_size.is_null() {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let addr = unsafe { &*address };
    if is_name_property(addr) {
        let known = object_id == K_AUDIO_OBJECT_PLUGIN_OBJECT
            || (!this.is_null()
                && unsafe { &*(this.cast::<VoxidHalDriverInstance>()) }
                    .non_rt
                    .lock()
                    .is_ok_and(|g| g.display_names.contains_key(&object_id)));
        if known {
            unsafe {
                *out_data_size = size_of::<*const c_void>() as UInt32;
            }
            return K_AUDIO_HARDWARE_NO_ERROR;
        }
    }
    unsafe {
        *out_data_size = 0;
    }
    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
}

unsafe extern "C" fn get_property_data(
    this: *mut c_void,
    object_id: AudioObjectID,
    _client_process_id: UInt32,
    address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: UInt32,
    _qualifier_data: *const c_void,
    in_data_size: UInt32,
    out_data_size: *mut UInt32,
    out_data: *mut c_void,
) -> OSStatus {
    if address.is_null() || out_data_size.is_null() {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let addr = unsafe { &*address };
    if !is_name_property(addr) {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let required = size_of::<*const c_void>() as UInt32;
    if out_data.is_null() || in_data_size < required {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
    }
    let name = if !this.is_null() {
        let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
        let guard = inst.non_rt.lock().ok();
        match guard.and_then(|g| g.display_names.get(&object_id).cloned()) {
            Some(n) => n,
            None if object_id == K_AUDIO_OBJECT_PLUGIN_OBJECT => "Voxid".to_string(),
            None => {
                unsafe {
                    *out_data_size = 0;
                }
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
        }
    } else if object_id == K_AUDIO_OBJECT_PLUGIN_OBJECT {
        "Voxid".to_string()
    } else {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    };
    let bytes = name.as_bytes();
    let cf_str = unsafe {
        CFStringCreateWithBytes(
            core::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
            0,
        )
    };
    if cf_str.is_null() {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    unsafe {
        *out_data.cast::<*const c_void>() = cf_str;
        *out_data_size = required;
    }
    K_AUDIO_HARDWARE_NO_ERROR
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
