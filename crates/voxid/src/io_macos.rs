//! macOS CoreAudio AUHAL input capture and monitor output streams (ADR 0013 / ADR 0015).

use std::ffi::{CStr, CString, c_char, c_void};
use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use crate::backend::SAMPLE_RATE_HZ;
use crate::backend::ring::OwnedSharedRing;
use crate::capture::{CaptureProducer, MAX_CAPTURE_FRAMES};
use crate::config::AppAudioSelector;
use crate::engine::{AudioGraph, EngineError};
use crate::io::{DirectCallbackProcessor, LossDetection, UsableDevices};
pub use crate::io::{OsOutputMuteBackend, OsOutputMuteGuard};
use crate::mixer::StereoFrame;
use crate::telemetry::DeviceLatencyMetrics;

type AudioObjectID = u32;
type AudioDeviceIOProcID = *mut c_void;
type AudioUnit = *mut c_void;
type OSStatus = i32;

const RTLD_DEFAULT: *mut c_void = (-2_isize) as *mut c_void;

const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
const K_AUDIO_HARDWARE_PROPERTY_SERVICE_RESTARTED: u32 = u32::from_be_bytes(*b"srst");
static COREAUDIO_SERVICE_RESTART_GENERATION: AtomicU64 = AtomicU64::new(0);
static SERVICE_RESTARTED_LISTENER_ONCE: Once = Once::new();
const K_AUDIO_HARDWARE_PROPERTY_DEVICES: u32 = u32::from_be_bytes(*b"dev#");
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE: u32 = u32::from_be_bytes(*b"dIn ");
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: u32 = u32::from_be_bytes(*b"dOut");
pub const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE: u32 =
    u32::from_be_bytes(*b"sOut");
const K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_PID_TO_PROCESS_OBJECT: u32 = u32::from_be_bytes(*b"id2p");
const K_AUDIO_HARDWARE_PROPERTY_PROCESS_OBJECT_LIST: u32 = u32::from_be_bytes(*b"prs#");
const K_AUDIO_PROCESS_PROPERTY_BUNDLE_ID: u32 = u32::from_be_bytes(*b"pbid");
const K_AUDIO_DEVICE_PROPERTY_DEVICE_UID: u32 = u32::from_be_bytes(*b"uid ");
const K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE: u32 = u32::from_be_bytes(*b"livn");
const K_AUDIO_DEVICE_PROPERTY_MUTE: u32 = u32::from_be_bytes(*b"mute");
const K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE: u32 = u32::from_be_bytes(*b"nsrt");
const K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE: u32 = u32::from_be_bytes(*b"fsiz");
const K_AUDIO_DEVICE_PROPERTY_LATENCY: u32 = u32::from_be_bytes(*b"ltnc");
const K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET: u32 = u32::from_be_bytes(*b"saft");
const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
const K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT: u32 = u32::from_be_bytes(*b"inpt");
const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: u32 = u32::from_be_bytes(*b"outp");
const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;

const K_AUDIO_UNIT_TYPE_OUTPUT: u32 = u32::from_be_bytes(*b"auou");
const K_AUDIO_UNIT_SUBTYPE_HAL_OUTPUT: u32 = u32::from_be_bytes(*b"ahal");
const K_AUDIO_UNIT_MANUFACTURER_APPLE: u32 = u32::from_be_bytes(*b"appl");

const K_AUDIO_UNIT_SCOPE_INPUT: u32 = 1;
const K_AUDIO_UNIT_SCOPE_OUTPUT: u32 = 2;
const K_AUDIO_UNIT_SCOPE_GLOBAL: u32 = 0;

const K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE: u32 = 2000;
const K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO: u32 = 2003;
const K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK: u32 = 2005;
const K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT: u32 = 8;
const K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK: u32 = 23;

const K_AUDIO_FORMAT_LINEAR_PCM: u32 = u32::from_be_bytes(*b"lpcm");
const K_AUDIO_FORMAT_FLAG_IS_FLOAT: u32 = 1;
const K_AUDIO_FORMAT_FLAG_IS_PACKED: u32 = 8;

#[repr(C)]
struct AudioObjectPropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[repr(C)]
struct AudioComponentDescription {
    component_type: u32,
    component_sub_type: u32,
    component_manufacturer: u32,
    component_flags: u32,
    component_flags_mask: u32,
}

#[repr(C)]
struct AudioStreamBasicDescription {
    sample_rate: f64,
    format_id: u32,
    format_flags: u32,
    bytes_per_packet: u32,
    frames_per_packet: u32,
    bytes_per_frame: u32,
    channels_per_frame: u32,
    bits_per_channel: u32,
    reserved: u32,
}

#[repr(C)]
struct AudioBuffer {
    number_channels: u32,
    data_byte_size: u32,
    data: *mut c_void,
}

#[repr(C)]
struct AudioBufferList {
    number_buffers: u32,
    buffers: [AudioBuffer; 1],
}

#[repr(C)]
struct AURenderCallbackStruct {
    input_proc: Option<
        unsafe extern "C" fn(
            in_ref_con: *mut c_void,
            io_action_flags: *mut u32,
            in_time_stamp: *const c_void,
            in_bus_number: u32,
            in_number_frames: u32,
            io_data: *mut AudioBufferList,
        ) -> OSStatus,
    >,
    input_proc_ref_con: *mut c_void,
}

type AudioUnitPropertyListenerProc = unsafe extern "C" fn(
    in_ref_con: *mut c_void,
    in_unit: AudioUnit,
    in_id: u32,
    in_scope: u32,
    in_element: u32,
);

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectIsPropertySettable(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        out_is_settable: *mut u8,
    ) -> OSStatus;
    fn AudioObjectGetPropertyDataSize(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        qualifier_data_size: u32,
        qualifier_data: *const c_void,
        out_data_size: *mut u32,
    ) -> OSStatus;
    fn AudioObjectGetPropertyData(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        qualifier_data_size: u32,
        qualifier_data: *const c_void,
        io_data_size: *mut u32,
        out_data: *mut c_void,
    ) -> OSStatus;
    fn AudioObjectSetPropertyData(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        qualifier_data_size: u32,
        qualifier_data: *const c_void,
        in_data_size: u32,
        in_data: *const c_void,
    ) -> OSStatus;
    fn AudioObjectAddPropertyListener(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        listener: unsafe extern "C" fn(
            AudioObjectID,
            u32,
            *const AudioObjectPropertyAddress,
            *mut c_void,
        ) -> OSStatus,
        client_data: *mut c_void,
    ) -> OSStatus;
    fn AudioDeviceCreateIOProcID(
        in_device: AudioObjectID,
        in_proc: unsafe extern "C" fn(
            AudioObjectID,
            *const c_void,
            *const AudioBufferList,
            *const c_void,
            *mut AudioBufferList,
            *const c_void,
            *mut c_void,
        ) -> OSStatus,
        in_client_data: *mut c_void,
        out_io_proc_id: *mut AudioDeviceIOProcID,
    ) -> OSStatus;
    fn AudioObjectRemovePropertyListener(
        object_id: AudioObjectID,
        address: *const AudioObjectPropertyAddress,
        listener: unsafe extern "C" fn(
            AudioObjectID,
            u32,
            *const AudioObjectPropertyAddress,
            *mut c_void,
        ) -> OSStatus,
        client_data: *mut c_void,
    ) -> OSStatus;
    fn AudioDeviceDestroyIOProcID(
        in_device: AudioObjectID,
        in_io_proc_id: AudioDeviceIOProcID,
    ) -> OSStatus;
    fn AudioDeviceStart(in_device: AudioObjectID, in_proc_id: AudioDeviceIOProcID) -> OSStatus;
    fn AudioDeviceStop(in_device: AudioObjectID, in_proc_id: AudioDeviceIOProcID) -> OSStatus;
}

unsafe extern "C" {
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *const c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioComponentFindNext(
        in_component: *mut c_void,
        in_desc: *const AudioComponentDescription,
    ) -> *mut c_void;
    fn AudioComponentInstanceNew(
        in_component: *mut c_void,
        out_instance: *mut AudioUnit,
    ) -> OSStatus;
    fn AudioComponentInstanceDispose(in_instance: AudioUnit) -> OSStatus;
    fn AudioUnitSetProperty(
        in_unit: AudioUnit,
        in_id: u32,
        in_scope: u32,
        in_element: u32,
        in_data: *const c_void,
        in_data_size: u32,
    ) -> OSStatus;
    fn AudioUnitGetProperty(
        in_unit: AudioUnit,
        in_id: u32,
        in_scope: u32,
        in_element: u32,
        out_data: *mut c_void,
        io_data_size: *mut u32,
    ) -> OSStatus;
    fn AudioUnitAddPropertyListener(
        in_unit: AudioUnit,
        in_id: u32,
        in_proc: AudioUnitPropertyListenerProc,
        in_proc_user_data: *mut c_void,
    ) -> OSStatus;
    fn AudioUnitRemovePropertyListenerWithUserData(
        in_unit: AudioUnit,
        in_id: u32,
        in_proc: AudioUnitPropertyListenerProc,
        in_proc_user_data: *mut c_void,
    ) -> OSStatus;
    fn AudioUnitInitialize(in_unit: AudioUnit) -> OSStatus;
    fn AudioUnitUninitialize(in_unit: AudioUnit) -> OSStatus;
    fn AudioOutputUnitStart(in_ci: AudioUnit) -> OSStatus;
    fn AudioOutputUnitStop(in_ci: AudioUnit) -> OSStatus;
    fn AudioUnitRender(
        in_unit: AudioUnit,
        io_action_flags: *mut u32,
        in_time_stamp: *const c_void,
        in_output_bus_number: u32,
        in_number_frames: u32,
        io_data: *mut AudioBufferList,
    ) -> OSStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFStringGetLength(the_string: *const c_void) -> isize;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut i8,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
}

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

fn cfstring_to_string(cf: *const c_void) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    let len = unsafe { CFStringGetLength(cf) };
    let cap = (len.max(0) as usize) * 4 + 1;
    let mut buf = vec![0_i8; cap];
    let ok = unsafe {
        CFStringGetCString(
            cf,
            buf.as_mut_ptr(),
            cap as isize,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if !ok {
        return None;
    }
    let cstr = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
    Some(cstr.to_string_lossy().into_owned())
}

fn device_uid(dev: AudioObjectID) -> Option<String> {
    device_string_property(dev, K_AUDIO_DEVICE_PROPERTY_DEVICE_UID)
}

fn device_string_property(dev: AudioObjectID, selector: u32) -> Option<String> {
    let addr = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut cf: *const c_void = ptr::null();
    let mut size = size_of::<*const c_void>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            dev,
            &addr,
            0,
            ptr::null(),
            &mut size,
            (&raw mut cf).cast::<c_void>(),
        )
    };
    if status != 0 || size != size_of::<*const c_void>() as u32 || cf.is_null() {
        return None;
    }
    let s = cfstring_to_string(cf);
    unsafe { CFRelease(cf) };
    s
}

fn device_sample_rate(dev: AudioObjectID) -> u32 {
    query_device_sample_rate(dev).unwrap_or(SAMPLE_RATE_HZ)
}

fn query_device_sample_rate(dev: AudioObjectID) -> Option<u32> {
    query_nominal_sample_rate(dev).map(|rate| rate.round() as u32)
}

fn query_nominal_sample_rate(dev: AudioObjectID) -> Option<f64> {
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut rate = f64::from(SAMPLE_RATE_HZ);
    let mut size = size_of::<f64>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            dev,
            &addr,
            0,
            ptr::null(),
            &mut size,
            (&raw mut rate).cast::<c_void>(),
        )
    };
    if status == 0 && size == size_of::<f64>() as u32 && rate.is_finite() && rate > 0.0 {
        Some(rate)
    } else {
        None
    }
}

/// Snapshot of OS default input, output, and system output device UIDs across
/// `coreaudiod` restarts (ADR 0115).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OsAudioDefaultDeviceSnapshot {
    pub input_uid: Option<String>,
    pub output_uid: Option<String>,
    pub system_output_uid: Option<String>,
}

/// Outcome of restoring OS default audio devices from an [`OsAudioDefaultDeviceSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OsAudioDefaultRestoreOutcome {
    pub input_restored: bool,
    pub output_restored: bool,
    pub system_output_restored: bool,
}

fn default_device_id_for_selector(selector: u32) -> Option<AudioObjectID> {
    let addr = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut id: AudioObjectID = 0;
    let mut size = size_of::<AudioObjectID>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            ptr::null(),
            &mut size,
            (&raw mut id).cast::<c_void>(),
        )
    };
    if status == 0 && id != 0 {
        Some(id)
    } else {
        None
    }
}

fn set_default_device_id_for_selector(selector: u32, device_id: AudioObjectID) -> bool {
    if device_id == 0 {
        return false;
    }
    let addr = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let status = unsafe {
        AudioObjectSetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            ptr::null(),
            size_of::<AudioObjectID>() as u32,
            (&raw const device_id).cast::<c_void>(),
        )
    };
    status == 0
}

/// Captures the current OS default input, output, and system output device UIDs (ADR 0115).
#[must_use]
pub fn capture_os_audio_defaults() -> OsAudioDefaultDeviceSnapshot {
    OsAudioDefaultDeviceSnapshot {
        input_uid: default_device_id_for_selector(K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE)
            .and_then(device_uid),
        output_uid: default_device_id_for_selector(K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE)
            .and_then(device_uid),
        system_output_uid: default_device_id_for_selector(
            K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE,
        )
        .and_then(device_uid),
    }
}

/// Restores OS default input, output, and system output devices using abstracted
/// `resolve_uid` and `set_default` callbacks (ADR 0115).
///
/// If a saved UID cannot be resolved (for example, the device disappeared), that
/// slot is skipped without returning an error.
pub fn restore_os_audio_defaults<R, S>(
    snapshot: &OsAudioDefaultDeviceSnapshot,
    mut resolve_uid: R,
    mut set_default: S,
) -> OsAudioDefaultRestoreOutcome
where
    R: FnMut(&str) -> Option<AudioObjectID>,
    S: FnMut(u32, AudioObjectID) -> bool,
{
    let mut outcome = OsAudioDefaultRestoreOutcome::default();
    let targets = [
        (
            snapshot.input_uid.as_deref(),
            K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE,
            &mut outcome.input_restored,
        ),
        (
            snapshot.output_uid.as_deref(),
            K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
            &mut outcome.output_restored,
        ),
        (
            snapshot.system_output_uid.as_deref(),
            K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE,
            &mut outcome.system_output_restored,
        ),
    ];
    for (uid_opt, selector, restored_flag) in targets {
        if let Some(uid) = uid_opt
            && let Some(id) = resolve_uid(uid)
        {
            *restored_flag = set_default(selector, id);
        }
    }
    outcome
}

/// Polls until all saved UIDs in `snapshot` are resolvable (up to `max_attempts`),
/// then restores surviving defaults via [`restore_os_audio_defaults`] (ADR 0115).
pub fn wait_and_restore_os_audio_defaults_with<R, S, W>(
    snapshot: &OsAudioDefaultDeviceSnapshot,
    max_attempts: usize,
    mut resolve_uid: R,
    set_default: S,
    mut sleep_step: W,
) -> OsAudioDefaultRestoreOutcome
where
    R: FnMut(&str) -> Option<AudioObjectID>,
    S: FnMut(u32, AudioObjectID) -> bool,
    W: FnMut(),
{
    let required_uids: Vec<&str> = [
        snapshot.input_uid.as_deref(),
        snapshot.output_uid.as_deref(),
        snapshot.system_output_uid.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();

    if required_uids.is_empty() {
        return OsAudioDefaultRestoreOutcome::default();
    }

    for attempt in 0..max_attempts {
        if required_uids.iter().all(|uid| resolve_uid(uid).is_some()) {
            break;
        }
        if attempt + 1 < max_attempts {
            sleep_step();
        }
    }

    restore_os_audio_defaults(snapshot, resolve_uid, set_default)
}

/// Polls CoreAudio up to 5 seconds (50 x 100 ms) for saved devices to reappear
/// after `coreaudiod` restart, then restores surviving OS default devices (ADR 0115).
pub fn wait_and_restore_os_audio_defaults(
    snapshot: &OsAudioDefaultDeviceSnapshot,
) -> OsAudioDefaultRestoreOutcome {
    wait_and_restore_os_audio_defaults_with(
        snapshot,
        50,
        |uid| resolve_exact_audio_object_id(Some(uid), false),
        set_default_device_id_for_selector,
        || std::thread::sleep(std::time::Duration::from_millis(100)),
    )
}

/// Returns the device UID string for the OS default input or output device, if available.
#[must_use]
pub fn default_device_uid(is_input: bool) -> Option<String> {
    let id = resolve_audio_object_id(None, is_input)?;
    device_uid(id)
}

/// CoreAudio `CATapMuteBehavior` の定数表現。
#[repr(isize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaTapMuteBehavior {
    Unmuted = 0,
    Muted = 1,
}

/// CoreAudio プロパティ読み書きのディスパッチ抽象化 (ADR 0132 テスト用モック対応)。
pub trait CoreAudioPropertyDispatch {
    fn is_property_settable(&self, object_id: u32, selector: u32, scope: u32, element: u32)
    -> bool;
    fn get_u32_property(
        &self,
        object_id: u32,
        selector: u32,
        scope: u32,
        element: u32,
    ) -> Result<u32, i32>;
    fn set_u32_property(
        &self,
        object_id: u32,
        selector: u32,
        scope: u32,
        element: u32,
        value: u32,
    ) -> Result<(), i32>;
}

struct RealCoreAudioPropertyDispatch;

impl CoreAudioPropertyDispatch for RealCoreAudioPropertyDispatch {
    fn is_property_settable(
        &self,
        object_id: u32,
        selector: u32,
        scope: u32,
        element: u32,
    ) -> bool {
        let addr = AudioObjectPropertyAddress {
            selector,
            scope,
            element,
        };
        let mut settable: u8 = 0;
        let status = unsafe { AudioObjectIsPropertySettable(object_id, &addr, &mut settable) };
        status == 0 && settable != 0
    }

    fn get_u32_property(
        &self,
        object_id: u32,
        selector: u32,
        scope: u32,
        element: u32,
    ) -> Result<u32, i32> {
        let addr = AudioObjectPropertyAddress {
            selector,
            scope,
            element,
        };
        let mut val: u32 = 0;
        let mut size: u32 = size_of::<u32>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                object_id,
                &addr,
                0,
                ptr::null(),
                &mut size,
                (&raw mut val).cast::<c_void>(),
            )
        };
        if status != 0 {
            Err(status)
        } else if size != size_of::<u32>() as u32 {
            Err(-1)
        } else {
            Ok(val)
        }
    }

    fn set_u32_property(
        &self,
        object_id: u32,
        selector: u32,
        scope: u32,
        element: u32,
        value: u32,
    ) -> Result<(), i32> {
        let addr = AudioObjectPropertyAddress {
            selector,
            scope,
            element,
        };
        let status = unsafe {
            AudioObjectSetPropertyData(
                object_id,
                &addr,
                0,
                ptr::null(),
                size_of::<u32>() as u32,
                (&raw const value).cast::<c_void>(),
            )
        };
        if status == 0 { Ok(()) } else { Err(status) }
    }
}

/// Resolves the preferred CoreAudio scope (`ScopeOutput` first, then `ScopeGlobal`)
/// for `kAudioDevicePropertyMute` (`'mute'`).
pub fn resolve_mute_scope_with<D: CoreAudioPropertyDispatch>(
    dispatch: &D,
    device_id: u32,
) -> Option<u32> {
    if dispatch.is_property_settable(
        device_id,
        K_AUDIO_DEVICE_PROPERTY_MUTE,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
        K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    ) {
        Some(K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT)
    } else if dispatch.is_property_settable(
        device_id,
        K_AUDIO_DEVICE_PROPERTY_MUTE,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    ) {
        Some(K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL)
    } else {
        None
    }
}

/// Returns whether `kAudioDevicePropertyMute` is settable in either output or global scope.
pub fn is_mute_settable_with<D: CoreAudioPropertyDispatch>(dispatch: &D, device_id: u32) -> bool {
    resolve_mute_scope_with(dispatch, device_id).is_some()
}

/// Reads `kAudioDevicePropertyMute` using `ScopeOutput` first, falling back to `ScopeGlobal`.
pub fn get_mute_with<D: CoreAudioPropertyDispatch>(
    dispatch: &D,
    device_id: u32,
) -> Result<bool, String> {
    let Some(scope) = resolve_mute_scope_with(dispatch, device_id) else {
        return Err(format!(
            "device {device_id} does not support kAudioDevicePropertyMute"
        ));
    };
    dispatch
        .get_u32_property(
            device_id,
            K_AUDIO_DEVICE_PROPERTY_MUTE,
            scope,
            K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        )
        .map(|v| v != 0)
        .map_err(|status| format!("AudioObjectGetPropertyData('mute') failed: OSStatus {status}"))
}

/// Writes `kAudioDevicePropertyMute` using `ScopeOutput` first, falling back to `ScopeGlobal`.
pub fn set_mute_with<D: CoreAudioPropertyDispatch>(
    dispatch: &D,
    device_id: u32,
    muted: bool,
) -> Result<(), String> {
    let Some(scope) = resolve_mute_scope_with(dispatch, device_id) else {
        return Err(format!(
            "device {device_id} does not support kAudioDevicePropertyMute"
        ));
    };
    dispatch
        .set_u32_property(
            device_id,
            K_AUDIO_DEVICE_PROPERTY_MUTE,
            scope,
            K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            u32::from(muted),
        )
        .map_err(|status| format!("AudioObjectSetPropertyData('mute') failed: OSStatus {status}"))
}

/// Real CoreAudio [`OsOutputMuteBackend`] implementation for macOS.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacOsOsOutputMuteBackend;

impl OsOutputMuteBackend for MacOsOsOutputMuteBackend {
    fn default_output_uid(&self) -> Option<String> {
        default_device_uid(false)
    }

    fn is_mute_settable(&self, device_uid: &str) -> bool {
        let Some(device_id) = resolve_exact_audio_object_id(Some(device_uid), false) else {
            return false;
        };
        is_mute_settable_with(&RealCoreAudioPropertyDispatch, device_id)
    }

    fn get_mute(&self, device_uid: &str) -> Result<bool, String> {
        let Some(device_id) = resolve_exact_audio_object_id(Some(device_uid), false) else {
            return Err(format!("OS output device `{device_uid}` not found"));
        };
        get_mute_with(&RealCoreAudioPropertyDispatch, device_id)
    }

    fn set_mute(&self, device_uid: &str, muted: bool) -> Result<(), String> {
        let Some(device_id) = resolve_exact_audio_object_id(Some(device_uid), false) else {
            return Err(format!("OS output device `{device_uid}` not found"));
        };
        set_mute_with(&RealCoreAudioPropertyDispatch, device_id, muted)
    }
}

/// Applies `CaTapMuteBehavior::Muted` when `mute_system_output == true`, returning an error
/// if `CATapDescription` does not respond to `setMuteBehavior:` (ADR 0132 `I4`/`I5`).
pub fn apply_tap_mute_behavior_with<R, S>(
    mute_system_output: bool,
    responds_to_set_mute_behavior: R,
    set_mute_behavior: S,
) -> Result<(), EngineError>
where
    R: FnOnce() -> bool,
    S: FnOnce(CaTapMuteBehavior),
{
    if !mute_system_output {
        return Ok(());
    }
    if !responds_to_set_mute_behavior() {
        return Err(EngineError::Ipc(
            "CATapDescription does not support setMuteBehavior: on this macOS version".to_string(),
        ));
    }
    set_mute_behavior(CaTapMuteBehavior::Muted);
    Ok(())
}

/// `kAudioHardwarePropertyServiceRestarted` (`'srst'`) の発火世代を返す (ADR 0124)。
#[must_use]
pub fn coreaudio_service_restart_generation() -> u64 {
    COREAUDIO_SERVICE_RESTART_GENERATION.load(Ordering::Acquire)
}

fn handle_service_restarted_notification<F: FnOnce()>(reregister: F) {
    COREAUDIO_SERVICE_RESTART_GENERATION.fetch_add(1, Ordering::Release);
    reregister();
}

unsafe extern "C" fn service_restarted_listener_proc(
    _object_id: AudioObjectID,
    _number_addresses: u32,
    _addresses: *const AudioObjectPropertyAddress,
    _client_data: *mut c_void,
) -> OSStatus {
    handle_service_restarted_notification(register_service_restarted_listener);
    0
}

fn register_service_restarted_listener() {
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_HARDWARE_PROPERTY_SERVICE_RESTARTED,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    unsafe {
        let _ = AudioObjectAddPropertyListener(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            service_restarted_listener_proc,
            ptr::null_mut(),
        );
    }
}

/// システムオブジェクトへ `'srst'` リスナーを登録する（冪等）(ADR 0124)。
pub fn ensure_service_restarted_listener_registered() {
    SERVICE_RESTARTED_LISTENER_ONCE.call_once(register_service_restarted_listener);
}

/// Test helper to simulate a `kAudioHardwarePropertyServiceRestarted` notification.
#[doc(hidden)]
pub fn bump_service_restart_generation_for_test() {
    COREAUDIO_SERVICE_RESTART_GENERATION.fetch_add(1, Ordering::Release);
}

/// Maximum number of 100 ms poll attempts when waiting for `coreaudiod` recovery (ADR 0124).
pub const COREAUDIO_RESTART_WAIT_MAX_ATTEMPTS: usize = 50;

/// Polling interval when waiting for `coreaudiod` recovery (ADR 0124).
pub const COREAUDIO_RESTART_WAIT_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(100);

/// Polls `probe_uid` up to `max_attempts` times until a default output device UID
/// is available after `coreaudiod` restart (ADR 0124 I4, A3).
pub fn wait_for_default_output_device_with<F, W>(
    max_attempts: usize,
    mut probe_uid: F,
    mut sleep_step: W,
) -> Option<String>
where
    F: FnMut() -> Option<String>,
    W: FnMut(),
{
    for attempt in 0..max_attempts {
        if let Some(uid) = probe_uid() {
            return Some(uid);
        }
        if attempt + 1 < max_attempts {
            sleep_step();
        }
    }
    None
}

/// Waits up to 5 seconds (50 x 100 ms) for `default_device_uid(false)` to return `Some(_)`
/// after `coreaudiod` restart (ADR 0124).
#[must_use]
pub fn wait_for_default_output_device() -> Option<String> {
    wait_for_default_output_device_with(
        COREAUDIO_RESTART_WAIT_MAX_ATTEMPTS,
        || default_device_uid(false),
        || std::thread::sleep(COREAUDIO_RESTART_WAIT_INTERVAL),
    )
}

fn get_u32_property(dev: AudioObjectID, selector: u32, scope: u32) -> Option<u32> {
    if dev == 0 {
        return None;
    }
    let addr = AudioObjectPropertyAddress {
        selector,
        scope,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut val: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            dev,
            &addr,
            0,
            ptr::null(),
            &mut size,
            (&raw mut val).cast::<c_void>(),
        )
    };
    if status == 0 { Some(val) } else { None }
}

fn set_device_buffer_frame_size(dev: AudioObjectID, requested_frames: u32) -> u32 {
    let requested = requested_frames.max(1);
    if dev == 0 {
        return requested;
    }
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let val = requested;
    let _ = unsafe {
        AudioObjectSetPropertyData(
            dev,
            &addr,
            0,
            ptr::null(),
            size_of::<u32>() as u32,
            (&raw const val).cast::<c_void>(),
        )
    };
    get_u32_property(
        dev,
        K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    )
    .filter(|&v| v > 0)
    .unwrap_or(requested)
}

/// Reads input or output `(device_latency_frames, safety_offset_frames)` without modifying
/// any CoreAudio properties (ADR 0188). Never panics; returns `(0, 0)` if unavailable.
#[must_use]
pub fn query_device_latency_for_scope(dev_id: AudioObjectID, is_input: bool) -> (u32, u32) {
    if dev_id == 0 {
        return (0, 0);
    }
    let dir_scope = if is_input {
        K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT
    } else {
        K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT
    };
    let device_latency_frames =
        get_u32_property(dev_id, K_AUDIO_DEVICE_PROPERTY_LATENCY, dir_scope)
            .or_else(|| {
                get_u32_property(
                    dev_id,
                    K_AUDIO_DEVICE_PROPERTY_LATENCY,
                    K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                )
            })
            .unwrap_or(0);
    let safety_offset_frames =
        get_u32_property(dev_id, K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET, dir_scope)
            .or_else(|| {
                get_u32_property(
                    dev_id,
                    K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET,
                    K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                )
            })
            .unwrap_or(0);
    (device_latency_frames, safety_offset_frames)
}

/// Reads current buffer frame size, device latency, and safety offset without modifying
/// any CoreAudio properties (ADR 0188). Never panics; returns safe defaults if unavailable.
#[must_use]
pub fn query_device_buffer_and_latency_metrics(
    dev_id: AudioObjectID,
    is_input: bool,
) -> DeviceLatencyMetrics {
    if dev_id == 0 {
        return DeviceLatencyMetrics::default();
    }
    let actual_buffer_frames = get_u32_property(
        dev_id,
        K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
        K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    )
    .unwrap_or(0);
    let (device_latency_frames, safety_offset_frames) =
        query_device_latency_for_scope(dev_id, is_input);
    DeviceLatencyMetrics {
        actual_buffer_frames,
        device_latency_frames,
        safety_offset_frames,
        graph_latency_frames: 0,
        ..Default::default()
    }
}

fn configure_full_duplex_metrics_with<F, G>(
    dev_id: AudioObjectID,
    requested_frames: u32,
    mut configure_output: F,
    mut query_input_latency: G,
) -> DeviceLatencyMetrics
where
    F: FnMut(AudioObjectID, u32, bool) -> DeviceLatencyMetrics,
    G: FnMut(AudioObjectID, bool) -> (u32, u32),
{
    let mut latency_metrics = configure_output(dev_id, requested_frames, false);
    latency_metrics.input_device_latency_frames = query_input_latency(dev_id, true).0;
    latency_metrics
}

/// Sets `kAudioDevicePropertyBufferFrameSize` on `dev_id` (if valid) and reads back
/// actual buffer size, device latency, and safety offset (ADR 0023).
/// Never panics; returns safe fallback metrics if the device or property is unavailable.
#[must_use]
pub fn configure_device_buffer_and_query_metrics(
    dev_id: AudioObjectID,
    requested_frames: u32,
    is_input: bool,
) -> DeviceLatencyMetrics {
    let requested = requested_frames.max(1);
    if dev_id == 0 {
        return DeviceLatencyMetrics {
            actual_buffer_frames: requested,
            device_latency_frames: 0,
            safety_offset_frames: 0,
            graph_latency_frames: 0,
            ..Default::default()
        };
    }
    let actual_buffer_frames = set_device_buffer_frame_size(dev_id, requested);
    let (device_latency_frames, safety_offset_frames) =
        query_device_latency_for_scope(dev_id, is_input);
    DeviceLatencyMetrics {
        actual_buffer_frames,
        device_latency_frames,
        safety_offset_frames,
        graph_latency_frames: 0,
        ..Default::default()
    }
}

fn resolve_exact_audio_object_id(uid: Option<&str>, is_input: bool) -> Option<AudioObjectID> {
    let non_empty = uid.filter(|s| !s.is_empty() && *s != "System Default");
    if let Some(target_uid) = non_empty {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_PROPERTY_DEVICES,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut size: u32 = 0;
        let status = unsafe {
            AudioObjectGetPropertyDataSize(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                0,
                ptr::null(),
                &mut size,
            )
        };
        if status == 0 && size > 0 {
            let count = (size as usize) / size_of::<AudioObjectID>();
            let mut ids = vec![0_u32; count];
            let status = unsafe {
                AudioObjectGetPropertyData(
                    K_AUDIO_OBJECT_SYSTEM_OBJECT,
                    &addr,
                    0,
                    ptr::null(),
                    &mut size,
                    ids.as_mut_ptr().cast::<c_void>(),
                )
            };
            if status == 0 {
                for id in ids {
                    if device_uid(id).as_deref() == Some(target_uid) {
                        return Some(id);
                    }
                }
            }
        }
        return None;
    }

    resolve_audio_object_id(None, is_input)
}

/// UIDs of the devices usable now and the OS default devices (root ADR 0259).
#[must_use]
#[cfg_attr(not(feature = "ipc"), allow(dead_code))]
pub(crate) fn usable_device_snapshot() -> UsableDevices {
    let query = CoreAudioDeviceState;
    UsableDevices {
        uids: all_device_ids()
            .into_iter()
            .filter(|&id| query.is_alive(id) == Some(true))
            .filter_map(device_uid)
            .collect(),
        default_input: default_device_uid(true),
        default_output: default_device_uid(false),
    }
}

#[cfg_attr(not(feature = "ipc"), allow(dead_code))]
fn all_device_ids() -> Vec<AudioObjectID> {
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_HARDWARE_PROPERTY_DEVICES,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut size: u32 = 0;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            ptr::null(),
            &mut size,
        )
    };
    if status != 0 {
        return Vec::new();
    }
    let mut ids = vec![0_u32; (size as usize) / size_of::<AudioObjectID>()];
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            ptr::null(),
            &mut size,
            ids.as_mut_ptr().cast::<c_void>(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    // The list may have become shorter between the two calls.
    ids.truncate((size as usize) / size_of::<AudioObjectID>());
    ids
}

fn resolve_audio_object_id(uid: Option<&str>, is_input: bool) -> Option<AudioObjectID> {
    if let Some(target_uid) = uid {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_HARDWARE_PROPERTY_DEVICES,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut size: u32 = 0;
        let status = unsafe {
            AudioObjectGetPropertyDataSize(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                0,
                ptr::null(),
                &mut size,
            )
        };
        if status == 0 && size > 0 {
            let count = (size as usize) / size_of::<AudioObjectID>();
            let mut ids = vec![0_u32; count];
            let status = unsafe {
                AudioObjectGetPropertyData(
                    K_AUDIO_OBJECT_SYSTEM_OBJECT,
                    &addr,
                    0,
                    ptr::null(),
                    &mut size,
                    ids.as_mut_ptr().cast::<c_void>(),
                )
            };
            if status == 0 {
                for id in ids {
                    if device_uid(id).as_deref() == Some(target_uid) {
                        return Some(id);
                    }
                }
            }
        }
    }

    let selector = if is_input {
        K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE
    } else {
        K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE
    };
    let addr = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut id: AudioObjectID = 0;
    let mut size = size_of::<AudioObjectID>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            ptr::null(),
            &mut size,
            (&raw mut id).cast::<c_void>(),
        )
    };
    if status == 0 && id != 0 {
        Some(id)
    } else {
        None
    }
}

fn new_hal_unit() -> Result<AudioUnit, EngineError> {
    let desc = AudioComponentDescription {
        component_type: K_AUDIO_UNIT_TYPE_OUTPUT,
        component_sub_type: K_AUDIO_UNIT_SUBTYPE_HAL_OUTPUT,
        component_manufacturer: K_AUDIO_UNIT_MANUFACTURER_APPLE,
        component_flags: 0,
        component_flags_mask: 0,
    };
    let comp = unsafe { AudioComponentFindNext(ptr::null_mut(), &desc) };
    if comp.is_null() {
        return Err(EngineError::Ipc(
            "CoreAudio HAL Output AudioComponent not found".to_string(),
        ));
    }
    let mut unit: AudioUnit = ptr::null_mut();
    let status = unsafe { AudioComponentInstanceNew(comp, &mut unit) };
    if status != 0 || unit.is_null() {
        return Err(EngineError::Ipc(format!(
            "AudioComponentInstanceNew failed: OSStatus {status}"
        )));
    }
    Ok(unit)
}

fn stereo_f32_asbd(sample_rate_hz: u32) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        sample_rate: f64::from(sample_rate_hz),
        format_id: K_AUDIO_FORMAT_LINEAR_PCM,
        format_flags: K_AUDIO_FORMAT_FLAG_IS_FLOAT | K_AUDIO_FORMAT_FLAG_IS_PACKED,
        bytes_per_packet: 8,
        frames_per_packet: 1,
        bytes_per_frame: 8,
        channels_per_frame: 2,
        bits_per_channel: 32,
        reserved: 0,
    }
}

/// Loss mark of one AUHAL stream. Once set it stays set until the stream is closed, and a
/// reopened stream gets a new mark (root ADR 0259).
#[derive(Debug)]
pub(crate) struct DeviceGate {
    /// Device set as `CurrentDevice` when the stream was opened.
    opened_device: AudioObjectID,
    /// 0 while the device is in use, otherwise the [`LossDetection`] that noticed the loss first.
    lost: AtomicU8,
}

impl DeviceGate {
    const fn new(opened_device: AudioObjectID) -> Self {
        Self {
            opened_device,
            lost: AtomicU8::new(0),
        }
    }

    fn mark_lost(&self, detected_by: LossDetection) {
        let _ = self.lost.compare_exchange(
            0,
            detected_by.as_u8(),
            Ordering::Release,
            Ordering::Relaxed,
        );
    }

    /// Read by the real-time callbacks: one atomic load.
    #[inline]
    fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire) != 0
    }

    pub(crate) fn loss(&self) -> Option<LossDetection> {
        LossDetection::from_u8(self.lost.load(Ordering::Acquire))
    }
}

/// Device state that decides whether a stream lost its device; replaced in tests.
trait DeviceStateQuery {
    /// `None` when the device cannot be asked.
    fn is_alive(&self, device: AudioObjectID) -> Option<bool>;
    fn current_device(&self, unit: AudioUnit) -> Option<AudioObjectID>;
}

struct CoreAudioDeviceState;

impl DeviceStateQuery for CoreAudioDeviceState {
    fn is_alive(&self, device: AudioObjectID) -> Option<bool> {
        get_u32_property(
            device,
            K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE,
            K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        )
        .map(|alive| alive != 0)
    }

    fn current_device(&self, unit: AudioUnit) -> Option<AudioObjectID> {
        let mut device: AudioObjectID = 0;
        let mut size = size_of::<AudioObjectID>() as u32;
        let status = unsafe {
            AudioUnitGetProperty(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
                K_AUDIO_UNIT_SCOPE_GLOBAL,
                0,
                (&raw mut device).cast::<c_void>(),
                &mut size,
            )
        };
        (status == 0).then_some(device)
    }
}

struct WatchedStream {
    id: usize,
    device: AudioObjectID,
    /// Address of the audio unit, 0 until it is attached.
    unit: usize,
    gate: Arc<DeviceGate>,
}

/// Open streams that the CoreAudio listeners look up by device or audio unit. The listeners get
/// no pointer into a stream, so one that runs while the stream closes touches no freed memory
/// (root ADR 0259). Never call CoreAudio while holding this lock.
static WATCHED_STREAMS: Mutex<Vec<WatchedStream>> = Mutex::new(Vec::new());
static NEXT_WATCH_ID: AtomicUsize = AtomicUsize::new(1);

fn with_watched_streams<R>(f: impl FnOnce(&mut Vec<WatchedStream>) -> R) -> R {
    f(&mut WATCHED_STREAMS
        .lock()
        .unwrap_or_else(PoisonError::into_inner))
}

fn watched_gates(matches: impl Fn(&WatchedStream) -> bool) -> Vec<Arc<DeviceGate>> {
    with_watched_streams(|streams| {
        streams
            .iter()
            .filter(|s| matches(s))
            .map(|s| Arc::clone(&s.gate))
            .collect()
    })
}

/// Judges by the state at the time of the call, not by the notification, so that a late
/// notification for a closed stream does not mark a reopened one.
fn handle_device_alive_changed(query: &impl DeviceStateQuery, device: AudioObjectID) {
    let gates = watched_gates(|s| s.device == device);
    if !gates.is_empty() && query.is_alive(device) != Some(true) {
        for gate in gates {
            gate.mark_lost(LossDetection::DeviceNotAlive);
        }
    }
}

fn handle_current_device_changed(query: &impl DeviceStateQuery, unit: AudioUnit) {
    for gate in watched_gates(|s| s.unit == unit as usize) {
        check_current_device(query, unit, &gate, LossDetection::CurrentDeviceChanged);
    }
}

fn check_current_device(
    query: &impl DeviceStateQuery,
    unit: AudioUnit,
    gate: &DeviceGate,
    detected_by: LossDetection,
) {
    if query.current_device(unit) != Some(gate.opened_device) {
        gate.mark_lost(detected_by);
    }
}

unsafe extern "C" fn device_alive_listener_proc(
    in_object_id: AudioObjectID,
    _in_number_addresses: u32,
    _in_addresses: *const AudioObjectPropertyAddress,
    _in_client_data: *mut c_void,
) -> OSStatus {
    handle_device_alive_changed(&CoreAudioDeviceState, in_object_id);
    0
}

unsafe extern "C" fn current_device_listener_proc(
    _in_ref_con: *mut c_void,
    in_unit: AudioUnit,
    _in_id: u32,
    _in_scope: u32,
    _in_element: u32,
) {
    handle_current_device_changed(&CoreAudioDeviceState, in_unit);
}

const DEVICE_IS_ALIVE_ADDRESS: AudioObjectPropertyAddress = AudioObjectPropertyAddress {
    selector: K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE,
    scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
};

/// Notices that one AUHAL stream lost the device it was opened on (root ADR 0259).
///
/// Call [`Self::detach`] after stopping the audio unit and before disposing of it.
pub(crate) struct StreamWatch {
    id: usize,
    unit: AudioUnit,
    gate: Arc<DeviceGate>,
    opened_uid: Option<String>,
    listens_to_device: bool,
}

impl StreamWatch {
    fn register(device: AudioObjectID, opened_uid: Option<String>) -> Self {
        let id = NEXT_WATCH_ID.fetch_add(1, Ordering::Relaxed);
        let gate = Arc::new(DeviceGate::new(device));
        with_watched_streams(|streams| {
            streams.push(WatchedStream {
                id,
                device,
                unit: 0,
                gate: Arc::clone(&gate),
            });
        });
        Self {
            id,
            unit: ptr::null_mut(),
            gate,
            opened_uid,
            listens_to_device: false,
        }
    }

    /// Starts listening for the loss of `device`. Call it before creating the audio unit:
    /// AUHAL adds its own listener when it takes the device, and moves to another device in it.
    /// CoreAudio calls the listeners in the order they were added.
    fn begin(device: AudioObjectID) -> Result<Self, EngineError> {
        let mut watch = Self::register(device, device_uid(device));
        let status = unsafe {
            AudioObjectAddPropertyListener(
                device,
                &DEVICE_IS_ALIVE_ADDRESS,
                device_alive_listener_proc,
                watch.client_data(),
            )
        };
        if status != 0 {
            return Err(EngineError::Ipc(format!(
                "CoreAudio device listener registration failed: OSStatus {status}"
            )));
        }
        watch.listens_to_device = true;
        Ok(watch)
    }

    /// Number that tells the listeners of two streams on one device apart; never dereferenced.
    const fn client_data(&self) -> *mut c_void {
        ptr::without_provenance_mut(self.id)
    }

    /// Lets the listener of the audio unit find this stream.
    fn publish_unit(&self, unit: AudioUnit) {
        with_watched_streams(|streams| {
            if let Some(stream) = streams.iter_mut().find(|s| s.id == self.id) {
                stream.unit = unit as usize;
            }
        });
    }

    /// Starts listening to `unit`, which already has the device set and is not started yet.
    fn attach_unit(&mut self, unit: AudioUnit) -> Result<(), EngineError> {
        let status = unsafe {
            AudioUnitAddPropertyListener(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
                current_device_listener_proc,
                self.client_data(),
            )
        };
        if status != 0 {
            return Err(EngineError::Ipc(format!(
                "CoreAudio AUHAL device listener registration failed: OSStatus {status}"
            )));
        }
        self.unit = unit;
        self.publish_unit(unit);
        self.confirm_device(&CoreAudioDeviceState)
    }

    /// Fails when the device went away before both listeners were in place.
    fn confirm_device(&self, query: &impl DeviceStateQuery) -> Result<(), EngineError> {
        let device = self.gate.opened_device;
        if query.is_alive(device) != Some(true) {
            self.gate.mark_lost(LossDetection::DeviceNotAlive);
        }
        check_current_device(
            query,
            self.unit,
            &self.gate,
            LossDetection::CurrentDeviceChanged,
        );
        if self.gate.is_lost() {
            return Err(EngineError::Ipc(format!(
                "macOS audio device {} not found any more while opening it",
                self.opened_uid.as_deref().unwrap_or("default")
            )));
        }
        Ok(())
    }

    /// Removes the listeners; later calls do nothing.
    fn detach(&mut self) {
        if !self.unit.is_null() {
            unsafe {
                AudioUnitRemovePropertyListenerWithUserData(
                    self.unit,
                    K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
                    current_device_listener_proc,
                    self.client_data(),
                );
            }
            self.unit = ptr::null_mut();
        }
        if self.listens_to_device {
            unsafe {
                AudioObjectRemovePropertyListener(
                    self.gate.opened_device,
                    &DEVICE_IS_ALIVE_ADDRESS,
                    device_alive_listener_proc,
                    self.client_data(),
                );
            }
            self.listens_to_device = false;
        }
        with_watched_streams(|streams| streams.retain(|s| s.id != self.id));
    }

    /// How the loss of the device was noticed, if it was lost.
    pub(crate) fn loss(&self) -> Option<LossDetection> {
        self.gate.loss()
    }

    /// Compares the current device with the opened one, for when no notification arrives.
    /// A lost stream is not asked: the call would wait until AUHAL has moved to another device. A
    /// stream without a unit has none to ask.
    #[cfg_attr(not(feature = "ipc"), allow(dead_code))]
    pub(crate) fn check_device(&self) {
        if self.gate.is_lost() || self.unit.is_null() {
            return;
        }
        check_current_device(
            &CoreAudioDeviceState,
            self.unit,
            &self.gate,
            LossDetection::PeriodicCheck,
        );
    }

    /// UID of the device the stream was opened on.
    pub(crate) fn opened_uid(&self) -> Option<&str> {
        self.opened_uid.as_deref()
    }
}

impl Drop for StreamWatch {
    fn drop(&mut self) {
        self.detach();
    }
}

/// Stops and disposes of the audio unit of a closing stream.
fn close_audio_unit(unit: AudioUnit, watch: &mut StreamWatch) {
    if unit.is_null() {
        return;
    }
    unsafe {
        AudioOutputUnitStop(unit);
        watch.detach();
        AudioUnitUninitialize(unit);
        AudioComponentInstanceDispose(unit);
    }
}

struct InputCallbackState {
    unit: AudioUnit,
    producer: CaptureProducer,
    gate: Arc<DeviceGate>,
    stop: Arc<AtomicBool>,
    scratch: [StereoFrame; MAX_CAPTURE_FRAMES],
}

impl InputCallbackState {
    /// Passes the captured frames on unless the device was lost: AUHAL may already be capturing
    /// from a device the user did not choose (root ADR 0259).
    fn deliver_captured(&self, frames: usize) {
        if !self.gate.is_lost() {
            let _ = self.producer.push_stereo_frames(&self.scratch[..frames]);
        }
    }
}

unsafe extern "C" fn input_callback(
    in_ref_con: *mut c_void,
    io_action_flags: *mut u32,
    in_time_stamp: *const c_void,
    in_bus_number: u32,
    in_number_frames: u32,
    _io_data: *mut AudioBufferList,
) -> OSStatus {
    let state = unsafe { &mut *(in_ref_con.cast::<InputCallbackState>()) };
    if state.stop.load(Ordering::Acquire) {
        return 0;
    }
    let frames = (in_number_frames as usize).min(MAX_CAPTURE_FRAMES);
    if frames == 0 {
        return 0;
    }

    let mut abl = AudioBufferList {
        number_buffers: 1,
        buffers: [AudioBuffer {
            number_channels: 2,
            data_byte_size: (frames * size_of::<StereoFrame>()) as u32,
            data: state.scratch.as_mut_ptr().cast::<c_void>(),
        }],
    };
    let status = unsafe {
        AudioUnitRender(
            state.unit,
            io_action_flags,
            in_time_stamp,
            in_bus_number,
            frames as u32,
            &mut abl,
        )
    };
    if status == 0 {
        state.deliver_captured(frames);
    }
    status
}

/// Active CoreAudio AUHAL input capture stream feeding a preallocated SPSC capture ring.
pub struct MacOsInputStream {
    unit: AudioUnit,
    watch: StreamWatch,
    state: Box<InputCallbackState>,
    device_latency_frames: u32,
    latency_metrics: DeviceLatencyMetrics,
    requested_buffer_frames: Option<u32>,
}

// AudioUnit handle is owned exclusively and stopped/disposed on drop.
unsafe impl Send for MacOsInputStream {}

impl MacOsInputStream {
    /// Opens a CoreAudio AUHAL input stream for `uid` (or the default input device).
    pub fn open(
        uid: Option<&str>,
        mut producer: CaptureProducer,
        requested_buffer_frames: Option<u32>,
    ) -> Result<Self, EngineError> {
        let dev_id = resolve_exact_audio_object_id(uid, true).ok_or_else(|| {
            EngineError::Ipc(format!(
                "no macOS input device found for {}",
                uid.unwrap_or("default")
            ))
        })?;
        let latency_metrics = if let Some(frames) = requested_buffer_frames {
            configure_device_buffer_and_query_metrics(dev_id, frames, true)
        } else {
            query_device_buffer_and_latency_metrics(dev_id, true)
        };
        let device_latency_frames = latency_metrics.device_latency_frames;
        let dev_rate = device_sample_rate(dev_id);
        producer.set_source_sample_rate_hz(dev_rate);

        let mut watch = StreamWatch::begin(dev_id)?;
        let unit = new_hal_unit()?;
        let enable_one: u32 = 1;
        let disable_zero: u32 = 0;
        unsafe {
            let s1 = AudioUnitSetProperty(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO,
                K_AUDIO_UNIT_SCOPE_INPUT,
                1,
                (&raw const enable_one).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
            let s2 = AudioUnitSetProperty(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO,
                K_AUDIO_UNIT_SCOPE_OUTPUT,
                0,
                (&raw const disable_zero).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
            let s3 = AudioUnitSetProperty(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
                K_AUDIO_UNIT_SCOPE_GLOBAL,
                0,
                (&raw const dev_id).cast::<c_void>(),
                size_of::<AudioObjectID>() as u32,
            );
            let asbd = stereo_f32_asbd(dev_rate);
            let s4 = AudioUnitSetProperty(
                unit,
                K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
                K_AUDIO_UNIT_SCOPE_OUTPUT,
                1,
                (&raw const asbd).cast::<c_void>(),
                size_of::<AudioStreamBasicDescription>() as u32,
            );
            if s1 != 0 || s2 != 0 || s3 != 0 || s4 != 0 {
                AudioComponentInstanceDispose(unit);
                return Err(EngineError::Ipc(format!(
                    "CoreAudio AUHAL input setup failed ({s1}, {s2}, {s3}, {s4})"
                )));
            }
        }

        let mut state = Box::new(InputCallbackState {
            unit,
            producer,
            gate: Arc::clone(&watch.gate),
            stop: Arc::new(AtomicBool::new(false)),
            scratch: [[0.0, 0.0]; MAX_CAPTURE_FRAMES],
        });

        let cb = AURenderCallbackStruct {
            input_proc: Some(input_callback),
            input_proc_ref_con: (&raw mut *state).cast::<c_void>(),
        };
        unsafe {
            let s_cb = AudioUnitSetProperty(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_SET_INPUT_CALLBACK,
                K_AUDIO_UNIT_SCOPE_GLOBAL,
                0,
                (&raw const cb).cast::<c_void>(),
                size_of::<AURenderCallbackStruct>() as u32,
            );
            if let Err(err) = watch.attach_unit(unit) {
                watch.detach();
                AudioComponentInstanceDispose(unit);
                return Err(err);
            }
            let s_init = AudioUnitInitialize(unit);
            let s_start = AudioOutputUnitStart(unit);
            if s_cb != 0 || s_init != 0 || s_start != 0 {
                close_audio_unit(unit, &mut watch);
                return Err(EngineError::Ipc(format!(
                    "CoreAudio AUHAL input start failed ({s_cb}, {s_init}, {s_start})"
                )));
            }
        }

        Ok(Self {
            unit,
            watch,
            state,
            device_latency_frames,
            latency_metrics,
            requested_buffer_frames,
        })
    }

    pub(crate) const fn watch(&self) -> &StreamWatch {
        &self.watch
    }
}

impl Drop for MacOsInputStream {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        close_audio_unit(self.unit, &mut self.watch);
    }
}

const MAX_OUTPUT_PRIME_WAIT_FRAMES: usize = 4800;

/// Primed ring-buffer reader used by [`MacOsOutputStream`] to wait for initial
/// fill (`avail >= target_fill_frames + n`) and apply a 10 ms fade-in from `0.0`.
pub struct PrimedOutputRingReader {
    ring: Arc<OwnedSharedRing>,
    primed: bool,
    prime_waited_frames: usize,
    prime_fade: crate::engine::smoothing::SmoothedParam,
    fade_frames: usize,
    last_output_frame: StereoFrame,
    in_underrun: bool,
    underrun_fade_out_pos: usize,
    underrun_anchor: StereoFrame,
    in_recovery: bool,
    recovery_fade_in_pos: usize,
    recovery_anchor: StereoFrame,
}

impl PrimedOutputRingReader {
    /// Creates a new primed ring reader for `ring`.
    #[must_use]
    pub fn new(ring: Arc<OwnedSharedRing>) -> Self {
        Self {
            ring,
            primed: false,
            prime_waited_frames: 0,
            prime_fade: crate::engine::smoothing::SmoothedParam::new(0.0),
            fade_frames: crate::engine::smoothing::ring_boundary_fade_frames_for_rate(
                SAMPLE_RATE_HZ,
            ),
            last_output_frame: [0.0, 0.0],
            in_underrun: false,
            underrun_fade_out_pos: 0,
            underrun_anchor: [0.0, 0.0],
            in_recovery: false,
            recovery_fade_in_pos: 0,
            recovery_anchor: [0.0, 0.0],
        }
    }

    /// Reads interleaved stereo frames into `dst`, waiting for initial priming
    /// up to `MAX_OUTPUT_PRIME_WAIT_FRAMES`, fading in over 10 ms once primed, and
    /// applying click-free 3 ms half-cosine fade-out/in across underrun boundaries (ADR 0188).
    pub fn read_interleaved(&mut self, dst: &mut [f32]) {
        let frames = dst.len() / 2;
        if frames * 2 < dst.len() {
            dst[frames * 2..].fill(0.0);
        }
        if frames == 0 {
            return;
        }
        if !self.primed {
            let target_fill_frames = frames.min(128);
            let required = target_fill_frames.saturating_add(frames);
            let avail = self.ring.as_view().available_frames();
            if avail < required && self.prime_waited_frames < MAX_OUTPUT_PRIME_WAIT_FRAMES {
                self.prime_waited_frames = self.prime_waited_frames.saturating_add(frames);
                dst.fill(0.0);
                return;
            }
            self.primed = true;
            self.prime_fade = crate::engine::smoothing::SmoothedParam::new(0.0);
            self.prime_fade.set_target(
                1.0,
                crate::engine::smoothing::smoothing_samples_for_rate(SAMPLE_RATE_HZ),
            );
        }

        let read_frames = self
            .ring
            .as_view()
            .read_frames(&mut dst[..frames * 2])
            .min(frames);
        if read_frames > 0 && self.in_underrun {
            self.in_underrun = false;
            self.underrun_fade_out_pos = 0;
            self.in_recovery = true;
            self.recovery_fade_in_pos = 0;
            self.recovery_anchor = self.last_output_frame;
        }

        let fade_len = self.fade_frames.max(1);
        let fade_len_f = fade_len as f32;
        for f in 0..read_frames {
            let prime_gain = if self.prime_fade.is_settled() {
                1.0
            } else {
                let g = self.prime_fade.current;
                let _ = self.prime_fade.next_sample();
                g
            };
            let primed_raw = [dst[f * 2] * prime_gain, dst[f * 2 + 1] * prime_gain];
            let out = if self.in_recovery {
                let pos = self.recovery_fade_in_pos;
                let t_in = (pos as f32) / fade_len_f;
                let w_in = 0.5 * (1.0 - (std::f32::consts::PI * t_in).cos());
                let blended = [
                    self.recovery_anchor[0] * (1.0 - w_in) + primed_raw[0] * w_in,
                    self.recovery_anchor[1] * (1.0 - w_in) + primed_raw[1] * w_in,
                ];
                self.recovery_fade_in_pos = pos.saturating_add(1);
                if self.recovery_fade_in_pos >= fade_len {
                    self.in_recovery = false;
                    self.recovery_fade_in_pos = 0;
                }
                blended
            } else {
                primed_raw
            };
            dst[f * 2] = out[0];
            dst[f * 2 + 1] = out[1];
            self.last_output_frame = out;
        }

        if read_frames < frames {
            if !self.in_underrun {
                self.in_underrun = true;
                self.underrun_fade_out_pos = 0;
                self.underrun_anchor = self.last_output_frame;
                self.in_recovery = false;
                self.recovery_fade_in_pos = 0;
            }
            for f in read_frames..frames {
                if !self.prime_fade.is_settled() {
                    let _ = self.prime_fade.next_sample();
                }
                let pos = self.underrun_fade_out_pos;
                let out = if pos < fade_len {
                    let env = 0.5
                        * (1.0 + (std::f32::consts::PI * ((pos + 1) as f32) / fade_len_f).cos());
                    self.underrun_fade_out_pos = pos.saturating_add(1);
                    [self.underrun_anchor[0] * env, self.underrun_anchor[1] * env]
                } else {
                    [0.0, 0.0]
                };
                dst[f * 2] = out[0];
                dst[f * 2 + 1] = out[1];
                self.last_output_frame = out;
            }
        }
    }
}

struct OutputCallbackState {
    reader: PrimedOutputRingReader,
    gate: Arc<DeviceGate>,
    stop: Arc<AtomicBool>,
}

fn validate_stereo_f32_output_buffer(buf: &AudioBuffer, requested_frames: u32) -> Option<usize> {
    if buf.data.is_null()
        || buf.number_channels != 2
        || !(buf.data as usize).is_multiple_of(align_of::<f32>())
        || requested_frames == 0
    {
        return None;
    }
    let frames = requested_frames as usize;
    let required_bytes = frames.checked_mul(size_of::<StereoFrame>())?;
    if (buf.data_byte_size as usize) < required_bytes {
        return None;
    }
    let total_samples = frames.checked_mul(2)?;
    if total_samples.checked_mul(size_of::<f32>())? > isize::MAX as usize {
        return None;
    }
    Some(total_samples)
}

unsafe fn stereo_f32_output_slice_mut(
    buf: &mut AudioBuffer,
    requested_frames: u32,
) -> Option<&mut [f32]> {
    let total_samples = validate_stereo_f32_output_buffer(buf, requested_frames)?;
    Some(unsafe { std::slice::from_raw_parts_mut(buf.data.cast::<f32>(), total_samples) })
}

unsafe extern "C" fn output_render_callback(
    in_ref_con: *mut c_void,
    _io_action_flags: *mut u32,
    _in_time_stamp: *const c_void,
    _in_bus_number: u32,
    in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> OSStatus {
    if io_data.is_null() {
        return 0;
    }
    let state = unsafe { &mut *(in_ref_con.cast::<OutputCallbackState>()) };
    let abl = unsafe { &mut *io_data };
    if abl.number_buffers == 0 {
        return 0;
    }
    let buf = &mut abl.buffers[0];
    let Some(dst) = (unsafe { stereo_f32_output_slice_mut(buf, in_number_frames) }) else {
        return 0;
    };
    if state.stop.load(Ordering::Acquire) {
        dst.fill(0.0);
        return 0;
    }
    state.reader.read_interleaved(dst);
    if state.gate.is_lost() {
        dst.fill(0.0);
    }
    0
}

/// Active CoreAudio AUHAL monitor output stream reading 48 kHz stereo from a ring buffer.
pub struct MacOsOutputStream {
    unit: AudioUnit,
    watch: StreamWatch,
    state: Box<OutputCallbackState>,
}

unsafe impl Send for MacOsOutputStream {}

impl MacOsOutputStream {
    /// Opens a CoreAudio AUHAL output stream for `uid` (or the default output device).
    pub fn open(
        uid: Option<&str>,
        ring: Arc<OwnedSharedRing>,
        requested_buffer_frames: Option<u32>,
    ) -> Result<Self, EngineError> {
        let dev_id = resolve_exact_audio_object_id(uid, false).ok_or_else(|| {
            EngineError::Ipc(format!(
                "no macOS output device found for {}",
                uid.unwrap_or("default")
            ))
        })?;
        if let Some(frames) = requested_buffer_frames {
            let _ = configure_device_buffer_and_query_metrics(dev_id, frames, false);
        }
        let mut watch = StreamWatch::begin(dev_id)?;
        let unit = new_hal_unit()?;
        let enable_one: u32 = 1;
        let disable_zero: u32 = 0;
        unsafe {
            let s1 = AudioUnitSetProperty(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO,
                K_AUDIO_UNIT_SCOPE_OUTPUT,
                0,
                (&raw const enable_one).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
            let s2 = AudioUnitSetProperty(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO,
                K_AUDIO_UNIT_SCOPE_INPUT,
                1,
                (&raw const disable_zero).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
            let s3 = AudioUnitSetProperty(
                unit,
                K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
                K_AUDIO_UNIT_SCOPE_GLOBAL,
                0,
                (&raw const dev_id).cast::<c_void>(),
                size_of::<AudioObjectID>() as u32,
            );
            let asbd = stereo_f32_asbd(SAMPLE_RATE_HZ);
            let s4 = AudioUnitSetProperty(
                unit,
                K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
                K_AUDIO_UNIT_SCOPE_INPUT,
                0,
                (&raw const asbd).cast::<c_void>(),
                size_of::<AudioStreamBasicDescription>() as u32,
            );
            if s1 != 0 || s2 != 0 || s3 != 0 || s4 != 0 {
                AudioComponentInstanceDispose(unit);
                return Err(EngineError::Ipc(format!(
                    "CoreAudio AUHAL output setup failed ({s1}, {s2}, {s3}, {s4})"
                )));
            }
        }

        let mut state = Box::new(OutputCallbackState {
            reader: PrimedOutputRingReader::new(ring),
            gate: Arc::clone(&watch.gate),
            stop: Arc::new(AtomicBool::new(false)),
        });
        let cb = AURenderCallbackStruct {
            input_proc: Some(output_render_callback),
            input_proc_ref_con: (&raw mut *state).cast::<c_void>(),
        };
        unsafe {
            let s_cb = AudioUnitSetProperty(
                unit,
                K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK,
                K_AUDIO_UNIT_SCOPE_INPUT,
                0,
                (&raw const cb).cast::<c_void>(),
                size_of::<AURenderCallbackStruct>() as u32,
            );
            if let Err(err) = watch.attach_unit(unit) {
                watch.detach();
                AudioComponentInstanceDispose(unit);
                return Err(err);
            }
            let s_init = AudioUnitInitialize(unit);
            let s_start = AudioOutputUnitStart(unit);
            if s_cb != 0 || s_init != 0 || s_start != 0 {
                close_audio_unit(unit, &mut watch);
                return Err(EngineError::Ipc(format!(
                    "CoreAudio AUHAL output start failed ({s_cb}, {s_init}, {s_start})"
                )));
            }
        }

        Ok(Self { unit, watch, state })
    }

    pub(crate) const fn watch(&self) -> &StreamWatch {
        &self.watch
    }
}

impl Drop for MacOsOutputStream {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        close_audio_unit(self.unit, &mut self.watch);
    }
}

struct DirectOutputCallbackState {
    published: Arc<AtomicBool>,
    processor: DirectCallbackProcessor,
    gate: Arc<DeviceGate>,
    stop: Arc<AtomicBool>,
    fade_out_requested: Arc<AtomicBool>,
    fade_out_done: Arc<AtomicBool>,
}

fn wait_for_fade_out_completion(fade_out_requested: &AtomicBool, fade_out_done: &AtomicBool) {
    fade_out_requested.store(true, Ordering::Release);
    let deadline = Instant::now() + Duration::from_millis(25);
    while !fade_out_done.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
}

unsafe extern "C" fn direct_output_render_callback(
    in_ref_con: *mut c_void,
    _io_action_flags: *mut u32,
    _in_time_stamp: *const c_void,
    _in_bus_number: u32,
    in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> OSStatus {
    if io_data.is_null() {
        return 0;
    }
    let state = unsafe { &mut *(in_ref_con.cast::<DirectOutputCallbackState>()) };
    let abl = unsafe { &mut *io_data };
    if abl.number_buffers == 0 {
        return 0;
    }
    let buf = &mut abl.buffers[0];
    let Some(dst) = (unsafe { stereo_f32_output_slice_mut(buf, in_number_frames) }) else {
        return 0;
    };
    if state.stop.load(Ordering::Acquire) || !state.published.load(Ordering::Acquire) {
        dst.fill(0.0);
        return 0;
    }
    if state.fade_out_requested.load(Ordering::Acquire) {
        state.processor.begin_fade_out();
    }
    state.processor.process_callback_interleaved(None, dst);
    if state.processor.is_fade_out_settled() {
        state.fade_out_done.store(true, Ordering::Release);
    }
    // The graph above keeps the virtual outputs, the recording and the meters running.
    if state.gate.is_lost() {
        dst.fill(0.0);
    }
    0
}

unsafe fn set_hal_io_enable(unit: AudioUnit, scope: u32, element: u32, enabled: bool) -> OSStatus {
    let val: u32 = u32::from(enabled);
    unsafe {
        AudioUnitSetProperty(
            unit,
            K_AUDIO_OUTPUT_UNIT_PROPERTY_ENABLE_IO,
            scope,
            element,
            (&raw const val).cast::<c_void>(),
            size_of::<u32>() as u32,
        )
    }
}

unsafe fn set_hal_device_and_render_callback(
    unit: AudioUnit,
    dev_id: AudioObjectID,
    callback: unsafe extern "C" fn(
        *mut c_void,
        *mut u32,
        *const c_void,
        u32,
        u32,
        *mut AudioBufferList,
    ) -> OSStatus,
    ref_con: *mut c_void,
    watch: &mut StreamWatch,
) -> Result<(), EngineError> {
    unsafe {
        let s_dev = AudioUnitSetProperty(
            unit,
            K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
            K_AUDIO_UNIT_SCOPE_GLOBAL,
            0,
            (&raw const dev_id).cast::<c_void>(),
            size_of::<AudioObjectID>() as u32,
        );
        let asbd = stereo_f32_asbd(SAMPLE_RATE_HZ);
        let s_fmt = AudioUnitSetProperty(
            unit,
            K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
            K_AUDIO_UNIT_SCOPE_INPUT,
            0,
            (&raw const asbd).cast::<c_void>(),
            size_of::<AudioStreamBasicDescription>() as u32,
        );
        let cb = AURenderCallbackStruct {
            input_proc: Some(callback),
            input_proc_ref_con: ref_con,
        };
        let s_cb = AudioUnitSetProperty(
            unit,
            K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK,
            K_AUDIO_UNIT_SCOPE_INPUT,
            0,
            (&raw const cb).cast::<c_void>(),
            size_of::<AURenderCallbackStruct>() as u32,
        );
        if s_dev != 0 || s_fmt != 0 || s_cb != 0 {
            return Err(EngineError::Ipc(format!(
                "CoreAudio AUHAL callback configuration failed ({s_dev}, {s_fmt}, {s_cb})"
            )));
        }
        watch.attach_unit(unit)?;
        let s_init = AudioUnitInitialize(unit);
        let s_start = AudioOutputUnitStart(unit);
        if s_init != 0 || s_start != 0 {
            AudioUnitUninitialize(unit);
            return Err(EngineError::Ipc(format!(
                "CoreAudio AUHAL start failed ({s_init}, {s_start})"
            )));
        }
    }
    Ok(())
}

const IO_CYCLE_USAGE: AudioObjectPropertyAddress = AudioObjectPropertyAddress {
    selector: u32::from_be_bytes(*b"ncyc"),
    scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
    element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
};

pub(crate) struct MacOsCycleUsage {
    id: AudioObjectID,
    uid: String,
    original: f32,
    changed: bool,
}

impl MacOsCycleUsage {
    const TARGET: f32 = 0.125;

    pub(crate) fn prepare(id: AudioObjectID, uid: String) -> Result<Self, EngineError> {
        let observed = device_uid(id);
        Self::prepare_with(&RealCoreAudioPropertyDispatch, id, uid, observed.as_deref())
    }

    fn prepare_with(
        dispatch: &impl CoreAudioPropertyDispatch,
        id: AudioObjectID,
        uid: String,
        observed: Option<&str>,
    ) -> Result<Self, EngineError> {
        let mut guard = Self {
            id,
            uid,
            original: 0.0,
            changed: false,
        };
        guard.check_identity(observed)?;
        if !dispatch.is_property_settable(
            id,
            IO_CYCLE_USAGE.selector,
            IO_CYCLE_USAGE.scope,
            IO_CYCLE_USAGE.element,
        ) {
            return Err(EngineError::Ipc(format!(
                "device {id}: I/O cycle usage is not settable"
            )));
        }
        guard.original = guard.read_with(dispatch)?;
        Ok(guard)
    }

    fn check_identity(&self, observed: Option<&str>) -> Result<(), EngineError> {
        if observed != Some(self.uid.as_str()) {
            return Err(EngineError::Ipc(format!(
                "device {}: physical output UID no longer matches",
                self.id
            )));
        }
        Ok(())
    }

    fn read_with(&self, dispatch: &impl CoreAudioPropertyDispatch) -> Result<f32, EngineError> {
        // CoreAudio's property is a Float32. The shared dispatch copies the same
        // four native-endian bytes, so decode the bit pattern rather than cast it.
        let value = dispatch
            .get_u32_property(
                self.id,
                IO_CYCLE_USAGE.selector,
                IO_CYCLE_USAGE.scope,
                IO_CYCLE_USAGE.element,
            )
            .map(f32::from_bits)
            .map_err(|status| {
                EngineError::Ipc(format!(
                    "device {}: I/O cycle usage read failed ({status})",
                    self.id
                ))
            })?;
        if !(0.0..=1.0).contains(&value) {
            return Err(EngineError::Ipc(format!(
                "device {}: invalid I/O cycle usage {value}",
                self.id
            )));
        }
        Ok(value)
    }

    fn write_with(
        &self,
        dispatch: &impl CoreAudioPropertyDispatch,
        value: f32,
    ) -> Result<(), EngineError> {
        dispatch
            .set_u32_property(
                self.id,
                IO_CYCLE_USAGE.selector,
                IO_CYCLE_USAGE.scope,
                IO_CYCLE_USAGE.element,
                value.to_bits(),
            )
            .map_err(|status| {
                EngineError::Ipc(format!(
                    "device {}: I/O cycle usage write {value} failed ({status})",
                    self.id
                ))
            })
    }

    pub(crate) fn activate(&mut self) -> Result<(), EngineError> {
        let observed = device_uid(self.id);
        self.activate_with(&RealCoreAudioPropertyDispatch, observed.as_deref())
    }

    fn activate_with(
        &mut self,
        dispatch: &impl CoreAudioPropertyDispatch,
        observed: Option<&str>,
    ) -> Result<(), EngineError> {
        self.check_identity(observed)?;
        self.changed = true;
        self.write_with(dispatch, Self::TARGET)?;
        self.verify_value(dispatch, Self::TARGET)
    }

    fn verify(&self) -> Result<(), EngineError> {
        self.check_identity(device_uid(self.id).as_deref())?;
        self.verify_value(&RealCoreAudioPropertyDispatch, Self::TARGET)
    }

    fn verify_value(
        &self,
        dispatch: &impl CoreAudioPropertyDispatch,
        expected: f32,
    ) -> Result<(), EngineError> {
        let actual = self.read_with(dispatch)?;
        if actual != expected {
            return Err(EngineError::Ipc(format!(
                "device {}: I/O cycle usage requested {expected}, read back {actual}",
                self.id
            )));
        }
        Ok(())
    }

    pub(crate) fn diagnostic(&self) -> String {
        format!(
            "device {}: validated System Audio, I/O cycle usage 0.125 verified (original {})",
            self.id, self.original
        )
    }

    pub(crate) fn restored_diagnostic(&self) -> String {
        format!(
            "device {}: I/O cycle usage restored and verified at {}",
            self.id, self.original
        )
    }

    pub(crate) fn restore(&mut self) -> Result<(), EngineError> {
        if self.changed {
            let observed = device_uid(self.id);
            self.restore_with(&RealCoreAudioPropertyDispatch, observed.as_deref())?;
        }
        Ok(())
    }

    fn restore_with(
        &mut self,
        dispatch: &impl CoreAudioPropertyDispatch,
        observed: Option<&str>,
    ) -> Result<(), EngineError> {
        if self.changed {
            self.check_identity(observed)?;
            self.write_with(dispatch, self.original)?;
            self.verify_value(dispatch, self.original)?;
            self.changed = false;
        }
        Ok(())
    }
}

impl Drop for MacOsCycleUsage {
    fn drop(&mut self) {
        if let Err(err) = self.restore() {
            eprintln!("validated System Audio restore failed: {err}");
        }
    }
}

/// The physical output and buffer negotiated before the capture rings are built.
pub(crate) struct MacOsDirectOutputDevice {
    id: AudioObjectID,
    buffer_frames: Option<u32>,
    rate_hz: Option<u32>,
    latency_metrics: DeviceLatencyMetrics,
}

impl MacOsDirectOutputDevice {
    fn resolve(uid: Option<&str>) -> Result<AudioObjectID, EngineError> {
        resolve_exact_audio_object_id(uid, false).ok_or_else(|| {
            EngineError::Ipc(format!(
                "no macOS output device found for {}",
                uid.unwrap_or("default")
            ))
        })
    }

    pub(crate) fn prepare(uid: Option<&str>, requested_frames: u32) -> Result<Self, EngineError> {
        let id = Self::resolve(uid)?;
        let latency_metrics =
            configure_device_buffer_and_query_metrics(id, requested_frames, false);
        Ok(Self::with_metrics(id, latency_metrics))
    }

    pub(crate) fn probe(uid: Option<&str>) -> Result<Self, EngineError> {
        let id = Self::resolve(uid)?;
        let mut device = Self::with_metrics(id, query_device_buffer_and_latency_metrics(id, false));
        device.rate_hz = query_nominal_sample_rate(id)
            .filter(|rate| rate.fract() == 0.0)
            .map(|rate| rate as u32);
        Ok(device)
    }

    fn with_metrics(id: AudioObjectID, latency_metrics: DeviceLatencyMetrics) -> Self {
        Self {
            id,
            buffer_frames: Self::buffer_frames(id),
            rate_hz: query_device_sample_rate(id),
            latency_metrics,
        }
    }

    fn buffer_frames(id: AudioObjectID) -> Option<u32> {
        RealCoreAudioPropertyDispatch
            .get_u32_property(
                id,
                K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            )
            .ok()
            .filter(|&frames| frames != 0)
    }

    pub(crate) fn timing(&self) -> Option<(u32, u32)> {
        Some((self.buffer_frames?, self.rate_hz?))
    }

    pub(crate) fn validated_identity(&self) -> Option<(AudioObjectID, String)> {
        let model = device_string_property(self.id, u32::from_be_bytes(*b"muid"));
        let maker = device_string_property(self.id, u32::from_be_bytes(*b"lmak"));
        if !is_validated_output_model(model.as_deref(), maker.as_deref()) {
            return None;
        }
        device_uid(self.id).map(|uid| (self.id, uid))
    }

    fn timing_changed(&self, validated_active: bool) -> bool {
        let previous = self.timing();
        let rate = if validated_active {
            query_nominal_sample_rate(self.id)
                .filter(|rate| *rate == 44_100.0)
                .map(|_| 44_100)
        } else {
            query_device_sample_rate(self.id)
        };
        let current = Self::buffer_frames(self.id).zip(rate);
        if previous == current {
            return false;
        }
        if validated_active {
            return true;
        }
        let Some(current) = current else { return false };
        if previous.is_some_and(|(_, rate)| rate > SAMPLE_RATE_HZ) || current.1 > SAMPLE_RATE_HZ {
            return true;
        }
        (previous == Some((512, 44_100)) || current == (512, 44_100))
            && self.validated_identity().is_some()
    }
}

fn is_validated_output_model(model: Option<&str>, manufacturer: Option<&str>) -> bool {
    model == Some("FOSTEX USB AUDIO HP-A4:1019:0011") && manufacturer == Some("FOSTEX")
}

/// CoreAudio AUHAL output stream that directly drives [`AudioGraph::process_block`]
/// from the hardware render callback without an intermediate sleep thread (ADR 0022).
pub struct MacOsDirectOutputDriver {
    unit: AudioUnit,
    watch: StreamWatch,
    state: Option<Box<DirectOutputCallbackState>>,
    device: MacOsDirectOutputDevice,
}

unsafe impl Send for MacOsDirectOutputDriver {}

impl MacOsDirectOutputDriver {
    /// Opens a direct-callback AUHAL output stream on `uid` (or OS default output when `None`).
    /// Returns an error if an explicit `uid` does not match any connected device.
    pub fn open(
        uid: Option<&str>,
        processor: DirectCallbackProcessor,
        requested_buffer_frames: u32,
    ) -> Result<Self, EngineError> {
        Self::open_recoverable(uid, processor, requested_buffer_frames).map_err(|(_, err)| err)
    }

    /// Opens a direct-callback AUHAL output stream, returning `processor` on failure.
    #[allow(clippy::result_large_err)]
    pub fn open_recoverable(
        uid: Option<&str>,
        processor: DirectCallbackProcessor,
        requested_buffer_frames: u32,
    ) -> Result<Self, (DirectCallbackProcessor, EngineError)> {
        Self::open_prepared(
            MacOsDirectOutputDevice::prepare(uid, requested_buffer_frames),
            processor,
            None,
            || Ok(()),
        )
    }

    #[allow(clippy::result_large_err)]
    pub(crate) fn open_prepared(
        device: Result<MacOsDirectOutputDevice, EngineError>,
        processor: DirectCallbackProcessor,
        usage: Option<&MacOsCycleUsage>,
        verify_capture: impl FnOnce() -> Result<(), EngineError>,
    ) -> Result<Self, (DirectCallbackProcessor, EngineError)> {
        let device = match device {
            Ok(device) => device,
            Err(err) => return Err((processor, err)),
        };
        let dev_id = device.id;
        let mut watch = match StreamWatch::begin(dev_id) {
            Ok(w) => w,
            Err(err) => return Err((processor, err)),
        };
        let unit = match new_hal_unit() {
            Ok(u) => u,
            Err(err) => return Err((processor, err)),
        };
        unsafe {
            let s1 = set_hal_io_enable(unit, K_AUDIO_UNIT_SCOPE_OUTPUT, 0, true);
            let s2 = set_hal_io_enable(unit, K_AUDIO_UNIT_SCOPE_INPUT, 1, false);
            if s1 != 0 || s2 != 0 {
                AudioComponentInstanceDispose(unit);
                return Err((
                    processor,
                    EngineError::Ipc(format!(
                        "CoreAudio AUHAL direct output IO setup failed ({s1}, {s2})"
                    )),
                ));
            }
        }

        let published = Arc::new(AtomicBool::new(usage.is_none()));
        let mut state = Box::new(DirectOutputCallbackState {
            published: Arc::clone(&published),
            processor,
            gate: Arc::clone(&watch.gate),
            stop: Arc::new(AtomicBool::new(false)),
            fade_out_requested: Arc::new(AtomicBool::new(false)),
            fade_out_done: Arc::new(AtomicBool::new(false)),
        });
        let ref_con = (&raw mut *state).cast::<c_void>();
        if let Err(err) = unsafe {
            set_hal_device_and_render_callback(
                unit,
                dev_id,
                direct_output_render_callback,
                ref_con,
                &mut watch,
            )
        } {
            watch.detach();
            unsafe { AudioComponentInstanceDispose(unit) };
            return Err((state.processor, err));
        }

        if let Some(usage) = usage {
            let verified = usage
                .verify()
                .and_then(|()| {
                    if MacOsDirectOutputDevice::buffer_frames(dev_id) == Some(512)
                        && query_nominal_sample_rate(dev_id) == Some(44_100.0)
                    {
                        Ok(())
                    } else {
                        Err(EngineError::Ipc(
                            "validated System Audio output timing changed at start".into(),
                        ))
                    }
                })
                .and_then(|()| verify_capture());
            if let Err(err) = verified {
                state.stop.store(true, Ordering::Release);
                close_audio_unit(unit, &mut watch);
                return Err((state.processor, err));
            }
            published.store(true, Ordering::Release);
        }
        Ok(Self {
            unit,
            watch,
            state: Some(state),
            device,
        })
    }

    pub(crate) const fn watch(&self) -> &StreamWatch {
        &self.watch
    }

    /// Returns the measured hardware buffer size and device latency metrics (ADR 0023).
    #[must_use]
    pub const fn latency_metrics(&self) -> DeviceLatencyMetrics {
        self.device.latency_metrics
    }

    pub(crate) fn validated_output(&self) -> (bool, Option<(u32, u32)>) {
        (
            self.device.validated_identity().is_some(),
            self.device.timing(),
        )
    }

    pub(crate) fn output_timing_changed(&self, validated_active: bool) -> bool {
        self.device.timing_changed(validated_active)
    }

    /// Stops the AUHAL stream and returns the owned [`AudioGraph`].
    pub fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError> {
        let Some(state) = self.state.take() else {
            return Ok(None);
        };
        wait_for_fade_out_completion(&state.fade_out_requested, &state.fade_out_done);
        state.stop.store(true, Ordering::Release);
        close_audio_unit(self.unit, &mut self.watch);
        Ok(Some(state.processor.into_graph()))
    }
}

impl Drop for MacOsDirectOutputDriver {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct FullDuplexCallbackState {
    unit: AudioUnit,
    processor: DirectCallbackProcessor,
    gate: Arc<DeviceGate>,
    stop: Arc<AtomicBool>,
    fade_out_requested: Arc<AtomicBool>,
    fade_out_done: Arc<AtomicBool>,
    render_error_count: Arc<AtomicU64>,
    last_render_status: Arc<std::sync::atomic::AtomicI32>,
    input_scratch: [StereoFrame; MAX_CAPTURE_FRAMES],
}

unsafe extern "C" fn full_duplex_render_callback(
    in_ref_con: *mut c_void,
    io_action_flags: *mut u32,
    in_time_stamp: *const c_void,
    _in_bus_number: u32,
    in_number_frames: u32,
    io_data: *mut AudioBufferList,
) -> OSStatus {
    if io_data.is_null() {
        return 0;
    }
    let state = unsafe { &mut *(in_ref_con.cast::<FullDuplexCallbackState>()) };
    let abl = unsafe { &mut *io_data };
    if abl.number_buffers == 0 {
        return 0;
    }
    let buf = &mut abl.buffers[0];
    let frames = (in_number_frames as usize).min(MAX_CAPTURE_FRAMES);
    let Some(dst) = (unsafe { stereo_f32_output_slice_mut(buf, frames as u32) }) else {
        return 0;
    };
    if state.stop.load(Ordering::Acquire) {
        dst.fill(0.0);
        return 0;
    }

    if state.gate.is_lost() {
        state.input_scratch[..frames].fill([0.0, 0.0]);
    } else {
        let mut in_abl = AudioBufferList {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: 2,
                data_byte_size: (frames * size_of::<StereoFrame>()) as u32,
                data: state.input_scratch.as_mut_ptr().cast::<c_void>(),
            }],
        };
        let status = unsafe {
            AudioUnitRender(
                state.unit,
                io_action_flags,
                in_time_stamp,
                1,
                frames as u32,
                &mut in_abl,
            )
        };
        if status != 0 {
            state.render_error_count.fetch_add(1, Ordering::Relaxed);
            state.last_render_status.store(status, Ordering::Relaxed);
        }
        // Frames captured while the device went away may come from another device.
        if status != 0 || state.gate.is_lost() {
            state.input_scratch[..frames].fill([0.0, 0.0]);
        }
    }
    if state.fade_out_requested.load(Ordering::Acquire) {
        state.processor.begin_fade_out();
    }
    state
        .processor
        .process_callback_interleaved(Some(&state.input_scratch[..frames]), &mut dst[..frames * 2]);
    if state.processor.is_fade_out_settled() {
        state.fade_out_done.store(true, Ordering::Release);
    }
    // The graph above keeps the virtual outputs, the recording and the meters running.
    if state.gate.is_lost() {
        dst.fill(0.0);
    }
    0
}

/// Single-device full-duplex CoreAudio AUHAL stream enabling both input bus 1
/// and output bus 0 on the same `AudioUnit` (ADR 0022).
pub struct MacOsFullDuplexStream {
    unit: AudioUnit,
    watch: StreamWatch,
    state: Option<Box<FullDuplexCallbackState>>,
    latency_metrics: DeviceLatencyMetrics,
    render_error_count: Arc<AtomicU64>,
    last_render_status: Arc<std::sync::atomic::AtomicI32>,
}

/// Returns `true` when `MacOsFullDuplexStream` must fall back to `OutputCallbackDirect`
/// because the physical device native sample rate differs from `SAMPLE_RATE_HZ` (ADR 0140).
#[must_use]
pub const fn should_fallback_full_duplex_for_sample_rate(dev_rate_hz: u32) -> bool {
    dev_rate_hz != 0 && dev_rate_hz != SAMPLE_RATE_HZ
}

/// Queries the native sample rate in Hz for the resolved full-duplex output device `uid`.
#[must_use]
pub(crate) fn full_duplex_device_sample_rate_hz(uid: Option<&str>) -> Option<u32> {
    let dev_id = resolve_exact_audio_object_id(uid, false)?;
    Some(device_sample_rate(dev_id))
}

unsafe impl Send for MacOsFullDuplexStream {}

/// Ordered AUHAL configuration step for `MacOsFullDuplexStream::open_recoverable` (ADR 0111).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum FullDuplexAuhalSetupStep {
    EnableIo {
        scope: u32,
        element: u32,
        enable: bool,
    },
    SetCurrentDevice {
        dev_id: u32,
    },
    SetStreamFormat {
        scope: u32,
        element: u32,
        sample_rate_hz: u32,
    },
    SetRenderCallback {
        scope: u32,
        element: u32,
    },
    Initialize,
    Start,
}

/// Builds the exact AUHAL property setup sequence for `MacOsFullDuplexStream::open_recoverable`
/// so `CURRENT_DEVICE` is bound before Bus 1 `STREAM_FORMAT` (ADR 0111 I3).
#[must_use]
#[doc(hidden)]
pub const fn build_full_duplex_auhal_setup_steps(
    dev_id: u32,
    dev_rate_hz: u32,
) -> [FullDuplexAuhalSetupStep; 8] {
    let bus1_rate = if dev_rate_hz == 0 {
        SAMPLE_RATE_HZ
    } else {
        dev_rate_hz
    };
    [
        FullDuplexAuhalSetupStep::EnableIo {
            scope: K_AUDIO_UNIT_SCOPE_INPUT,
            element: 1,
            enable: true,
        },
        FullDuplexAuhalSetupStep::EnableIo {
            scope: K_AUDIO_UNIT_SCOPE_OUTPUT,
            element: 0,
            enable: true,
        },
        FullDuplexAuhalSetupStep::SetCurrentDevice { dev_id },
        FullDuplexAuhalSetupStep::SetStreamFormat {
            scope: K_AUDIO_UNIT_SCOPE_OUTPUT,
            element: 1,
            sample_rate_hz: bus1_rate,
        },
        FullDuplexAuhalSetupStep::SetStreamFormat {
            scope: K_AUDIO_UNIT_SCOPE_INPUT,
            element: 0,
            sample_rate_hz: bus1_rate,
        },
        FullDuplexAuhalSetupStep::SetRenderCallback {
            scope: K_AUDIO_UNIT_SCOPE_INPUT,
            element: 0,
        },
        FullDuplexAuhalSetupStep::Initialize,
        FullDuplexAuhalSetupStep::Start,
    ]
}

unsafe fn execute_full_duplex_auhal_setup(
    unit: AudioUnit,
    dev_id: AudioObjectID,
    dev_rate_hz: u32,
    callback: unsafe extern "C" fn(
        *mut c_void,
        *mut u32,
        *const c_void,
        u32,
        u32,
        *mut AudioBufferList,
    ) -> OSStatus,
    ref_con: *mut c_void,
    watch: &mut StreamWatch,
) -> Result<(), EngineError> {
    let steps = build_full_duplex_auhal_setup_steps(dev_id, dev_rate_hz);
    let mut initialized = false;
    for step in steps {
        if step == FullDuplexAuhalSetupStep::Initialize {
            watch.attach_unit(unit)?;
        }
        let status = unsafe {
            match step {
                FullDuplexAuhalSetupStep::EnableIo {
                    scope,
                    element,
                    enable,
                } => set_hal_io_enable(unit, scope, element, enable),
                FullDuplexAuhalSetupStep::SetCurrentDevice { dev_id } => AudioUnitSetProperty(
                    unit,
                    K_AUDIO_OUTPUT_UNIT_PROPERTY_CURRENT_DEVICE,
                    K_AUDIO_UNIT_SCOPE_GLOBAL,
                    0,
                    (&raw const dev_id).cast::<c_void>(),
                    size_of::<AudioObjectID>() as u32,
                ),
                FullDuplexAuhalSetupStep::SetStreamFormat {
                    scope,
                    element,
                    sample_rate_hz,
                } => {
                    let asbd = stereo_f32_asbd(sample_rate_hz);
                    AudioUnitSetProperty(
                        unit,
                        K_AUDIO_UNIT_PROPERTY_STREAM_FORMAT,
                        scope,
                        element,
                        (&raw const asbd).cast::<c_void>(),
                        size_of::<AudioStreamBasicDescription>() as u32,
                    )
                }
                FullDuplexAuhalSetupStep::SetRenderCallback { scope, element } => {
                    let cb = AURenderCallbackStruct {
                        input_proc: Some(callback),
                        input_proc_ref_con: ref_con,
                    };
                    AudioUnitSetProperty(
                        unit,
                        K_AUDIO_UNIT_PROPERTY_SET_RENDER_CALLBACK,
                        scope,
                        element,
                        (&raw const cb).cast::<c_void>(),
                        size_of::<AURenderCallbackStruct>() as u32,
                    )
                }
                FullDuplexAuhalSetupStep::Initialize => {
                    let s = AudioUnitInitialize(unit);
                    if s == 0 {
                        initialized = true;
                    }
                    s
                }
                FullDuplexAuhalSetupStep::Start => AudioOutputUnitStart(unit),
            }
        };
        if status != 0 {
            if initialized {
                unsafe { AudioUnitUninitialize(unit) };
            }
            return Err(EngineError::Ipc(format!(
                "CoreAudio AUHAL full-duplex setup failed at {step:?} (status={status})"
            )));
        }
    }
    Ok(())
}

impl MacOsFullDuplexStream {
    /// Opens a full-duplex AUHAL stream on `uid` (or OS default output when `None`).
    /// Returns an error if an explicit `uid` does not match any connected device.
    pub fn open(
        uid: Option<&str>,
        processor: DirectCallbackProcessor,
        requested_buffer_frames: u32,
    ) -> Result<Self, EngineError> {
        Self::open_recoverable(uid, processor, requested_buffer_frames).map_err(|(_, err)| err)
    }

    /// Opens a full-duplex AUHAL stream, returning `processor` on failure.
    #[allow(clippy::result_large_err)]
    pub fn open_recoverable(
        uid: Option<&str>,
        processor: DirectCallbackProcessor,
        requested_buffer_frames: u32,
    ) -> Result<Self, (DirectCallbackProcessor, EngineError)> {
        let Some(dev_id) = resolve_exact_audio_object_id(uid, false) else {
            return Err((
                processor,
                EngineError::Ipc(format!(
                    "no macOS full-duplex device found for {}",
                    uid.unwrap_or("default")
                )),
            ));
        };
        let latency_metrics = configure_full_duplex_metrics_with(
            dev_id,
            requested_buffer_frames,
            configure_device_buffer_and_query_metrics,
            query_device_latency_for_scope,
        );
        let dev_rate_hz = device_sample_rate(dev_id);
        if should_fallback_full_duplex_for_sample_rate(dev_rate_hz) {
            return Err((
                processor,
                EngineError::Ipc(format!(
                    "CoreAudio AUHAL full-duplex native sample rate {dev_rate_hz} Hz != {SAMPLE_RATE_HZ} Hz; fallback required"
                )),
            ));
        }
        let mut watch = match StreamWatch::begin(dev_id) {
            Ok(w) => w,
            Err(err) => return Err((processor, err)),
        };
        let unit = match new_hal_unit() {
            Ok(u) => u,
            Err(err) => return Err((processor, err)),
        };

        let render_error_count = Arc::new(AtomicU64::new(0));
        let last_render_status = Arc::new(std::sync::atomic::AtomicI32::new(0));
        let mut state = Box::new(FullDuplexCallbackState {
            unit,
            processor,
            gate: Arc::clone(&watch.gate),
            stop: Arc::new(AtomicBool::new(false)),
            fade_out_requested: Arc::new(AtomicBool::new(false)),
            fade_out_done: Arc::new(AtomicBool::new(false)),
            render_error_count: Arc::clone(&render_error_count),
            last_render_status: Arc::clone(&last_render_status),
            input_scratch: [[0.0, 0.0]; MAX_CAPTURE_FRAMES],
        });
        let ref_con = (&raw mut *state).cast::<c_void>();
        if let Err(err) = unsafe {
            execute_full_duplex_auhal_setup(
                unit,
                dev_id,
                dev_rate_hz,
                full_duplex_render_callback,
                ref_con,
                &mut watch,
            )
        } {
            watch.detach();
            unsafe { AudioComponentInstanceDispose(unit) };
            return Err((state.processor, err));
        }

        Ok(Self {
            unit,
            watch,
            state: Some(state),
            latency_metrics,
            render_error_count,
            last_render_status,
        })
    }

    pub(crate) const fn watch(&self) -> &StreamWatch {
        &self.watch
    }

    /// Returns the number of `AudioUnitRender` errors observed on the full-duplex input bus.
    #[must_use]
    pub fn render_error_count(&self) -> u64 {
        self.render_error_count.load(Ordering::Relaxed)
    }

    /// Returns the last non-zero `OSStatus` returned by `AudioUnitRender`, if any.
    #[must_use]
    pub fn last_render_status(&self) -> i32 {
        self.last_render_status.load(Ordering::Relaxed)
    }

    /// Returns the measured hardware buffer size and device latency metrics (ADR 0023).
    #[must_use]
    pub const fn latency_metrics(&self) -> DeviceLatencyMetrics {
        self.latency_metrics
    }

    /// Stops the full-duplex AUHAL stream and returns the owned [`AudioGraph`].
    pub fn stop(&mut self) -> Result<Option<AudioGraph>, EngineError> {
        let Some(state) = self.state.take() else {
            return Ok(None);
        };
        wait_for_fade_out_completion(&state.fade_out_requested, &state.fade_out_done);
        state.stop.store(true, Ordering::Release);
        close_audio_unit(self.unit, &mut self.watch);
        Ok(Some(state.processor.into_graph()))
    }
}

impl Drop for MacOsFullDuplexStream {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

type CreateProcessTapFn =
    unsafe extern "C" fn(description: *mut c_void, out_tap_id: *mut AudioObjectID) -> OSStatus;
type DestroyProcessTapFn = unsafe extern "C" fn(tap_id: AudioObjectID) -> OSStatus;
type CreateAggregateDeviceFn =
    unsafe extern "C" fn(description: *const c_void, out_device_id: *mut AudioObjectID) -> OSStatus;
type DestroyAggregateDeviceFn = unsafe extern "C" fn(device_id: AudioObjectID) -> OSStatus;

#[derive(Clone, Copy)]
struct ProcessTapSymbols {
    create_process_tap: CreateProcessTapFn,
    destroy_process_tap: DestroyProcessTapFn,
    create_aggregate_device: CreateAggregateDeviceFn,
    destroy_aggregate_device: DestroyAggregateDeviceFn,
}

unsafe fn load_symbol<T: Copy>(name: &CStr) -> Result<T, EngineError> {
    let ptr = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
    if ptr.is_null() {
        return Err(EngineError::Ipc(format!(
            "CoreAudio symbol {} unavailable on this macOS version",
            name.to_string_lossy()
        )));
    }
    Ok(unsafe { std::mem::transmute_copy(&ptr) })
}

impl ProcessTapSymbols {
    fn load() -> Result<Self, EngineError> {
        unsafe {
            Ok(Self {
                create_process_tap: load_symbol(c"AudioHardwareCreateProcessTap")?,
                destroy_process_tap: load_symbol(c"AudioHardwareDestroyProcessTap")?,
                create_aggregate_device: load_symbol(c"AudioHardwareCreateAggregateDevice")?,
                destroy_aggregate_device: load_symbol(c"AudioHardwareDestroyAggregateDevice")?,
            })
        }
    }
}

fn translate_pid_to_process_object(pid: u32) -> Option<AudioObjectID> {
    let pid_i32 = i32::try_from(pid).ok().filter(|&p| p > 0)?;
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_HARDWARE_PROPERTY_TRANSLATE_PID_TO_PROCESS_OBJECT,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut proc_obj: AudioObjectID = 0;
    let mut out_size = size_of::<AudioObjectID>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            size_of::<i32>() as u32,
            (&raw const pid_i32).cast::<c_void>(),
            &mut out_size,
            (&raw mut proc_obj).cast::<c_void>(),
        )
    };
    if status == 0 && proc_obj != 0 {
        Some(proc_obj)
    } else {
        None
    }
}

/// Maximum number of attempts to open a system-audio tap that excludes Voxid itself.
pub const OWN_PROCESS_OBJECT_MAX_ATTEMPTS: usize = 20;

/// Interval between attempts to identify Voxid's own CoreAudio process object.
pub const OWN_PROCESS_OBJECT_RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// Opens a global tap that excludes Voxid's own CoreAudio process object.
///
/// Without the exclusion the tap captures Voxid's own output, and mutes it when the tap
/// mutes the OS output, so `open` is never called until `query_own_process` returns an ID.
/// A `coreaudiod` restart invalidates process object IDs, so the ID and the restart
/// generation are read again after `open`; when either changed, the result is dropped and
/// the open is attempted again. Returns an error after `max_attempts`.
///
/// Blocks the caller in `sleep_step`, so it must not run on an audio callback thread.
pub fn open_excluding_own_process_with<T, Q, G, O, W>(
    max_attempts: usize,
    mut query_own_process: Q,
    mut service_generation: G,
    mut open: O,
    mut sleep_step: W,
) -> Result<T, EngineError>
where
    Q: FnMut() -> Option<AudioObjectID>,
    G: FnMut() -> u64,
    O: FnMut(AudioObjectID) -> Result<T, EngineError>,
    W: FnMut(),
{
    for attempt in 0..max_attempts {
        let generation = service_generation();
        if let Some(own_process) = query_own_process() {
            let opened = open(own_process);
            if query_own_process() == Some(own_process) && service_generation() == generation {
                return opened;
            }
        }
        if attempt + 1 < max_attempts {
            sleep_step();
        }
    }
    Err(EngineError::Ipc(format!(
        "could not identify Voxid's own CoreAudio process object after {max_attempts} attempts; \
         the system audio stream was not opened because it would capture and mute Voxid itself"
    )))
}

fn get_process_bundle_id(proc_obj: AudioObjectID) -> Option<String> {
    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_PROCESS_PROPERTY_BUNDLE_ID,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut cf: *const c_void = ptr::null();
    let mut size = size_of::<*const c_void>() as u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            proc_obj,
            &addr,
            0,
            ptr::null(),
            &mut size,
            (&raw mut cf).cast::<c_void>(),
        )
    };
    if status != 0 || cf.is_null() {
        return None;
    }
    let s = cfstring_to_string(cf);
    unsafe { CFRelease(cf) };
    s
}

fn resolve_process_object(selector: &AppAudioSelector) -> Result<AudioObjectID, EngineError> {
    if let Some(pid) = selector.pid {
        return translate_pid_to_process_object(pid).ok_or_else(|| {
            EngineError::Ipc(format!("no CoreAudio process object found for PID {pid}"))
        });
    }

    let addr = AudioObjectPropertyAddress {
        selector: K_AUDIO_HARDWARE_PROPERTY_PROCESS_OBJECT_LIST,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut size: u32 = 0;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            ptr::null(),
            &mut size,
        )
    };
    if status != 0 || size == 0 {
        return Err(EngineError::Ipc(
            "failed to enumerate CoreAudio process objects".to_string(),
        ));
    }
    let count = (size as usize) / size_of::<AudioObjectID>();
    let mut proc_ids = vec![0_u32; count];
    let status = unsafe {
        AudioObjectGetPropertyData(
            K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            ptr::null(),
            &mut size,
            proc_ids.as_mut_ptr().cast::<c_void>(),
        )
    };
    if status != 0 {
        return Err(EngineError::Ipc(format!(
            "AudioObjectGetPropertyData(process list) failed: OSStatus {status}"
        )));
    }

    let target_bundle = selector
        .bundle_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let target_proc = selector
        .process_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    for obj in proc_ids {
        let Some(bundle) = get_process_bundle_id(obj) else {
            continue;
        };
        if let Some(tb) = target_bundle
            && bundle.eq_ignore_ascii_case(tb)
        {
            return Ok(obj);
        }
        if let Some(tp) = target_proc
            && bundle
                .rsplit('.')
                .next()
                .is_some_and(|short| short.eq_ignore_ascii_case(tp))
        {
            return Ok(obj);
        }
    }

    Err(EngineError::Ipc(
        "no matching CoreAudio process object found for application selector".to_string(),
    ))
}

unsafe fn objc_send0(obj: *mut c_void, sel: *mut c_void) -> *mut c_void {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel) }
}

unsafe fn objc_send1_ptr(obj: *mut c_void, sel: *mut c_void, a1: *mut c_void) -> *mut c_void {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel, a1) }
}

unsafe fn objc_send1_u32(obj: *mut c_void, sel: *mut c_void, a1: u32) -> *mut c_void {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, u32) -> *mut c_void =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel, a1) }
}

unsafe fn objc_send1_cstr(obj: *mut c_void, sel: *mut c_void, a1: *const c_char) -> *mut c_void {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel, a1) }
}

unsafe fn objc_send_void0(obj: *mut c_void, sel: *mut c_void) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void) =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel) };
}

unsafe fn objc_send_bool1_sel(obj: *mut c_void, sel: *mut c_void, arg_sel: *mut c_void) -> bool {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> u8 =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel, arg_sel) != 0 }
}

unsafe fn objc_send_void1_isize(obj: *mut c_void, sel: *mut c_void, arg: isize) {
    let f: unsafe extern "C" fn(*mut c_void, *mut c_void, isize) =
        unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel, arg) };
}

unsafe fn objc_send2_objs_count(
    obj: *mut c_void,
    sel: *mut c_void,
    objs: *const *mut c_void,
    count: usize,
) -> *mut c_void {
    let f: unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        *const *mut c_void,
        usize,
    ) -> *mut c_void = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel, objs, count) }
}

unsafe fn objc_send3_dict(
    obj: *mut c_void,
    sel: *mut c_void,
    objs: *const *mut c_void,
    keys: *const *mut c_void,
    count: usize,
) -> *mut c_void {
    let f: unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        *const *mut c_void,
        *const *mut c_void,
        usize,
    ) -> *mut c_void = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
    unsafe { f(obj, sel, objs, keys, count) }
}

fn ns_string_from_str(s: &str) -> Result<*mut c_void, EngineError> {
    let cstr = CString::new(s).map_err(|_| EngineError::Ipc("interior NUL in string".into()))?;
    unsafe {
        let cls = objc_getClass(c"NSString".as_ptr()).cast_mut();
        if cls.is_null() {
            return Err(EngineError::Ipc("NSString class unavailable".to_string()));
        }
        let sel = sel_registerName(c"stringWithUTF8String:".as_ptr()).cast_mut();
        Ok(objc_send1_cstr(cls, sel, cstr.as_ptr()))
    }
}

struct ProcessTapCallbackState {
    producer: CaptureProducer,
    stop: Arc<AtomicBool>,
}

unsafe extern "C" fn tap_ioproc_callback(
    _in_device: AudioObjectID,
    _in_now: *const c_void,
    in_input_data: *const AudioBufferList,
    _in_input_time: *const c_void,
    _out_output_data: *mut AudioBufferList,
    _in_output_time: *const c_void,
    in_client_data: *mut c_void,
) -> OSStatus {
    if in_client_data.is_null() || in_input_data.is_null() {
        return 0;
    }
    let state = unsafe { &*(in_client_data.cast::<ProcessTapCallbackState>()) };
    if state.stop.load(Ordering::Acquire) {
        return 0;
    }
    let abl = unsafe { &*in_input_data };
    if abl.number_buffers == 0 {
        return 0;
    }
    let buf = &abl.buffers[0];
    if buf.data.is_null()
        || !(buf.data as usize).is_multiple_of(align_of::<f32>())
        || buf.data_byte_size == 0
        || buf.number_channels == 0
    {
        return 0;
    }
    let ch = u16::try_from(buf.number_channels).unwrap_or(2);
    let sample_count = (buf.data_byte_size as usize) / size_of::<f32>();
    if sample_count == 0 {
        return 0;
    }
    let samples = unsafe { std::slice::from_raw_parts(buf.data.cast::<f32>(), sample_count) };
    let _ = state.producer.push_interleaved_frames(samples, ch);
    0
}

/// Active CoreAudio Process Tap capture stream (macOS 14.2+, ADR 0013) feeding an SPSC ring.
pub struct MacOsProcessTapStream {
    tap_id: AudioObjectID,
    aggregate_device_id: AudioObjectID,
    ioproc_id: Option<AudioDeviceIOProcID>,
    state: Box<ProcessTapCallbackState>,
    fns: ProcessTapSymbols,
    latency_metrics: DeviceLatencyMetrics,
    requested_buffer_frames: Option<u32>,
}

unsafe impl Send for MacOsProcessTapStream {}

fn verify_tap_buffer(id: AudioObjectID, requested: u32, phase: &str) -> Result<u32, EngineError> {
    let actual = MacOsDirectOutputDevice::buffer_frames(id);
    if actual == Some(requested) {
        Ok(requested)
    } else {
        Err(EngineError::Ipc(format!(
            "validated System Audio tap: requested {requested} frames, read back {actual:?} {phase}"
        )))
    }
}

fn set_validated_tap_buffer(id: AudioObjectID, frames: u32) -> Result<(), EngineError> {
    let address = AudioObjectPropertyAddress {
        selector: K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let status = unsafe {
        AudioObjectSetPropertyData(
            id,
            &address,
            0,
            ptr::null(),
            size_of::<u32>() as u32,
            (&raw const frames).cast(),
        )
    };
    if status != 0 {
        return Err(EngineError::Ipc(format!(
            "validated System Audio tap: setting {frames} frames failed ({status})"
        )));
    }
    verify_tap_buffer(id, frames, "before start").map(|_| ())
}

#[derive(Clone, Copy)]
enum TapBufferRequest {
    Preferred(Option<u32>),
    Required(u32),
}

impl MacOsProcessTapStream {
    /// Opens a global stereo system-audio tap (`InputSourceKind::SystemAudio`) that excludes
    /// Voxid itself, or returns an error when Voxid's process object stays unknown.
    pub fn open_system_audio(
        producer: CaptureProducer,
        requested_buffer_frames: Option<u32>,
        mute_system_output: bool,
    ) -> Result<Self, EngineError> {
        Self::open_system_audio_inner(
            producer,
            TapBufferRequest::Preferred(requested_buffer_frames),
            mute_system_output,
        )
    }

    pub(crate) fn open_validated_system_audio(
        producer: CaptureProducer,
        frames: u32,
        mute_system_output: bool,
    ) -> Result<Self, EngineError> {
        Self::open_system_audio_inner(
            producer,
            TapBufferRequest::Required(frames),
            mute_system_output,
        )
    }

    fn open_system_audio_inner(
        producer: CaptureProducer,
        buffer: TapBufferRequest,
        mute_system_output: bool,
    ) -> Result<Self, EngineError> {
        open_excluding_own_process_with(
            OWN_PROCESS_OBJECT_MAX_ATTEMPTS,
            || translate_pid_to_process_object(std::process::id()),
            coreaudio_service_restart_generation,
            |own_process| {
                Self::open_tap(
                    None,
                    Some(own_process),
                    producer.clone(),
                    buffer,
                    mute_system_output,
                )
            },
            || std::thread::sleep(OWN_PROCESS_OBJECT_RETRY_INTERVAL),
        )
    }

    /// Opens a stereo mixdown tap for the target application (`InputSourceKind::Application`).
    pub fn open_application(
        selector: &AppAudioSelector,
        producer: CaptureProducer,
        requested_buffer_frames: Option<u32>,
    ) -> Result<Self, EngineError> {
        let target_proc = resolve_process_object(selector)?;
        Self::open_tap(
            Some(target_proc),
            None,
            producer,
            TapBufferRequest::Preferred(requested_buffer_frames),
            false,
        )
    }

    fn open_tap(
        include_proc: Option<AudioObjectID>,
        exclude_proc: Option<AudioObjectID>,
        mut producer: CaptureProducer,
        buffer: TapBufferRequest,
        mute_system_output: bool,
    ) -> Result<Self, EngineError> {
        let fns = ProcessTapSymbols::load()?;
        let tap_desc_cls = unsafe { objc_getClass(c"CATapDescription".as_ptr()).cast_mut() };
        if tap_desc_cls.is_null() {
            return Err(EngineError::Ipc(
                "CATapDescription class unavailable on this macOS version".to_string(),
            ));
        }

        let pool = unsafe { objc_autoreleasePoolPush() };
        let res = Self::open_tap_in_pool(
            fns,
            tap_desc_cls,
            include_proc,
            exclude_proc,
            &mut producer,
            buffer,
            mute_system_output,
        );
        unsafe { objc_autoreleasePoolPop(pool) };

        let (tap_id, aggregate_device_id, latency_metrics) = res?;

        let mut state = Box::new(ProcessTapCallbackState {
            producer,
            stop: Arc::new(AtomicBool::new(false)),
        });
        let ref_con = (&raw mut *state).cast::<c_void>();
        let mut ioproc_id: AudioDeviceIOProcID = ptr::null_mut();
        let s_cb = unsafe {
            AudioDeviceCreateIOProcID(
                aggregate_device_id,
                tap_ioproc_callback,
                ref_con,
                &mut ioproc_id,
            )
        };
        if s_cb != 0 || ioproc_id.is_null() {
            unsafe {
                (fns.destroy_aggregate_device)(aggregate_device_id);
                (fns.destroy_process_tap)(tap_id);
            }
            return Err(EngineError::Ipc(format!(
                "AudioDeviceCreateIOProcID failed: OSStatus {s_cb}"
            )));
        }

        let s_start = unsafe { AudioDeviceStart(aggregate_device_id, ioproc_id) };
        if s_start != 0 {
            unsafe {
                AudioDeviceDestroyIOProcID(aggregate_device_id, ioproc_id);
                (fns.destroy_aggregate_device)(aggregate_device_id);
                (fns.destroy_process_tap)(tap_id);
            }
            return Err(EngineError::Ipc(format!(
                "AudioDeviceStart(process tap) failed: OSStatus {s_start}"
            )));
        }

        let mut stream = Self {
            tap_id,
            aggregate_device_id,
            ioproc_id: Some(ioproc_id),
            state,
            fns,
            latency_metrics,
            requested_buffer_frames: match buffer {
                TapBufferRequest::Preferred(frames) => frames,
                TapBufferRequest::Required(frames) => Some(frames),
            },
        };
        if let TapBufferRequest::Required(frames) = buffer {
            stream.latency_metrics.actual_buffer_frames =
                verify_tap_buffer(aggregate_device_id, frames, "after start")?;
        }
        Ok(stream)
    }

    fn open_tap_in_pool(
        fns: ProcessTapSymbols,
        tap_desc_cls: *mut c_void,
        include_proc: Option<AudioObjectID>,
        exclude_proc: Option<AudioObjectID>,
        producer: &mut CaptureProducer,
        buffer: TapBufferRequest,
        mute_system_output: bool,
    ) -> Result<(AudioObjectID, AudioObjectID, DeviceLatencyMetrics), EngineError> {
        unsafe {
            let ns_array_cls = objc_getClass(c"NSArray".as_ptr()).cast_mut();
            let ns_number_cls = objc_getClass(c"NSNumber".as_ptr()).cast_mut();
            let ns_dict_cls = objc_getClass(c"NSDictionary".as_ptr()).cast_mut();
            if ns_array_cls.is_null() || ns_number_cls.is_null() || ns_dict_cls.is_null() {
                return Err(EngineError::Ipc(
                    "Foundation Objective-C classes unavailable".to_string(),
                ));
            }

            let sel_alloc = sel_registerName(c"alloc".as_ptr()).cast_mut();
            let sel_release = sel_registerName(c"release".as_ptr()).cast_mut();
            let sel_num_u32 = sel_registerName(c"numberWithUnsignedInt:".as_ptr()).cast_mut();
            let sel_arr_objs = sel_registerName(c"arrayWithObjects:count:".as_ptr()).cast_mut();
            let sel_dict_objs =
                sel_registerName(c"dictionaryWithObjects:forKeys:count:".as_ptr()).cast_mut();

            let make_proc_array = |proc_opt: Option<AudioObjectID>| -> *mut c_void {
                if let Some(proc_id) = proc_opt {
                    let num = objc_send1_u32(ns_number_cls, sel_num_u32, proc_id);
                    let objs = [num];
                    objc_send2_objs_count(ns_array_cls, sel_arr_objs, objs.as_ptr(), 1)
                } else {
                    objc_send2_objs_count(ns_array_cls, sel_arr_objs, ptr::null(), 0)
                }
            };

            let desc_alloc = objc_send0(tap_desc_cls, sel_alloc);
            if desc_alloc.is_null() {
                return Err(EngineError::Ipc(
                    "failed to allocate CATapDescription".to_string(),
                ));
            }
            let desc = if let Some(target) = include_proc {
                let procs = make_proc_array(Some(target));
                let sel_init =
                    sel_registerName(c"initStereoMixdownOfProcesses:".as_ptr()).cast_mut();
                objc_send1_ptr(desc_alloc, sel_init, procs)
            } else {
                let excludes = make_proc_array(exclude_proc);
                let sel_init =
                    sel_registerName(c"initStereoGlobalTapButExcludeProcesses:".as_ptr())
                        .cast_mut();
                objc_send1_ptr(desc_alloc, sel_init, excludes)
            };
            if desc.is_null() {
                return Err(EngineError::Ipc(
                    "failed to initialize CATapDescription".to_string(),
                ));
            }

            let sel_responds = sel_registerName(c"respondsToSelector:".as_ptr()).cast_mut();
            let sel_set_mute_behavior = sel_registerName(c"setMuteBehavior:".as_ptr()).cast_mut();
            if let Err(err) = apply_tap_mute_behavior_with(
                mute_system_output,
                || objc_send_bool1_sel(desc, sel_responds, sel_set_mute_behavior),
                |behavior| objc_send_void1_isize(desc, sel_set_mute_behavior, behavior as isize),
            ) {
                objc_send_void0(desc, sel_release);
                return Err(err);
            }

            let uuid_obj = objc_send0(desc, sel_registerName(c"UUID".as_ptr()).cast_mut());
            let uuid_nsstr = if uuid_obj.is_null() {
                ptr::null_mut()
            } else {
                objc_send0(
                    uuid_obj,
                    sel_registerName(c"UUIDString".as_ptr()).cast_mut(),
                )
            };
            let Some(tap_uid) = cfstring_to_string(uuid_nsstr.cast_const()) else {
                objc_send_void0(desc, sel_release);
                return Err(EngineError::Ipc(
                    "CATapDescription returned no UUIDString".to_string(),
                ));
            };

            let mut tap_id: AudioObjectID = 0;
            let s_tap = (fns.create_process_tap)(desc, &mut tap_id);
            objc_send_void0(desc, sel_release);
            if s_tap != 0 || tap_id == 0 {
                return Err(EngineError::Ipc(format!(
                    "AudioHardwareCreateProcessTap failed: OSStatus {s_tap}"
                )));
            }

            let sub_tap_key = ns_string_from_str("uid")?;
            let sub_tap_val = ns_string_from_str(&tap_uid)?;
            let sub_tap_dict = objc_send3_dict(
                ns_dict_cls,
                sel_dict_objs,
                [sub_tap_val].as_ptr(),
                [sub_tap_key].as_ptr(),
                1,
            );
            let taps_array =
                objc_send2_objs_count(ns_array_cls, sel_arr_objs, [sub_tap_dict].as_ptr(), 1);

            let agg_uid = format!("com.voxid.tap.{tap_uid}");
            let k_name = ns_string_from_str("name")?;
            let v_name = ns_string_from_str("voxid-process-tap")?;
            let k_uid = ns_string_from_str("uid")?;
            let v_uid = ns_string_from_str(&agg_uid)?;
            let k_private = ns_string_from_str("private")?;
            let v_one = objc_send1_u32(ns_number_cls, sel_num_u32, 1);
            let k_autostart = ns_string_from_str("tapautostart")?;
            let k_taps = ns_string_from_str("taps")?;

            let keys = [k_name, k_uid, k_private, k_autostart, k_taps];
            let vals = [v_name, v_uid, v_one, v_one, taps_array];
            let agg_dict =
                objc_send3_dict(ns_dict_cls, sel_dict_objs, vals.as_ptr(), keys.as_ptr(), 5);

            let mut agg_device_id: AudioObjectID = 0;
            let s_agg = (fns.create_aggregate_device)(agg_dict.cast_const(), &mut agg_device_id);
            if s_agg != 0 || agg_device_id == 0 {
                (fns.destroy_process_tap)(tap_id);
                return Err(EngineError::Ipc(format!(
                    "AudioHardwareCreateAggregateDevice failed: OSStatus {s_agg}"
                )));
            }

            let latency_metrics = match buffer {
                TapBufferRequest::Required(frames) => {
                    if let Err(err) = set_validated_tap_buffer(agg_device_id, frames) {
                        (fns.destroy_aggregate_device)(agg_device_id);
                        (fns.destroy_process_tap)(tap_id);
                        return Err(err);
                    }
                    query_device_buffer_and_latency_metrics(agg_device_id, true)
                }
                TapBufferRequest::Preferred(Some(frames)) => {
                    configure_device_buffer_and_query_metrics(agg_device_id, frames, true)
                }
                TapBufferRequest::Preferred(None) => {
                    query_device_buffer_and_latency_metrics(agg_device_id, true)
                }
            };
            let dev_rate = device_sample_rate(agg_device_id);
            producer.set_source_sample_rate_hz(dev_rate);

            Ok((tap_id, agg_device_id, latency_metrics))
        }
    }
}

impl Drop for MacOsProcessTapStream {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        unsafe {
            if let Some(ioproc_id) = self.ioproc_id.take() {
                AudioDeviceStop(self.aggregate_device_id, ioproc_id);
                AudioDeviceDestroyIOProcID(self.aggregate_device_id, ioproc_id);
            }
            if self.aggregate_device_id != 0 {
                (self.fns.destroy_aggregate_device)(self.aggregate_device_id);
            }
            if self.tap_id != 0 {
                (self.fns.destroy_process_tap)(self.tap_id);
            }
        }
    }
}

/// Active macOS input capture stream (AUHAL physical device or CoreAudio Process Tap).
pub enum MacOsCaptureStream {
    AuHal(MacOsInputStream),
    ProcessTap(MacOsProcessTapStream),
}

impl MacOsCaptureStream {
    pub(crate) fn verify_validated_tap(&self, frames: u32) -> Result<(), EngineError> {
        let Self::ProcessTap(tap) = self else {
            return Err(EngineError::Ipc(
                "validated System Audio input is not a process tap".into(),
            ));
        };
        verify_tap_buffer(tap.aggregate_device_id, frames, "after output start").map(|_| ())
    }

    /// Returns the measured hardware buffer and latency metrics for this stream (ADR 0188).
    #[must_use]
    pub const fn latency_metrics(&self) -> DeviceLatencyMetrics {
        match self {
            Self::AuHal(s) => s.latency_metrics,
            Self::ProcessTap(s) => s.latency_metrics,
        }
    }

    /// Returns the measured hardware buffer size in frames for this stream (ADR 0188).
    #[must_use]
    pub const fn actual_buffer_frames(&self) -> u32 {
        self.latency_metrics().actual_buffer_frames
    }

    /// Returns the measured input device latency in frames (ADR 0108, ADR 0188).
    #[must_use]
    pub const fn device_latency_frames(&self) -> u32 {
        match self {
            Self::AuHal(s) => s.device_latency_frames,
            Self::ProcessTap(s) => s.latency_metrics.device_latency_frames,
        }
    }

    /// Watch of the opened device; a process tap does not follow a device (root ADR 0259).
    pub(crate) const fn watch(&self) -> Option<&StreamWatch> {
        match self {
            Self::AuHal(s) => Some(s.watch()),
            Self::ProcessTap(_) => None,
        }
    }

    /// Returns the requested capture buffer size in frames, if specified (ADR 0188).
    #[must_use]
    pub const fn requested_buffer_frames(&self) -> Option<u32> {
        match self {
            Self::AuHal(s) => s.requested_buffer_frames,
            Self::ProcessTap(s) => s.requested_buffer_frames,
        }
    }
}

/// Test-only helper verifying `MacOsProcessTapStream` field storage and
/// `MacOsCaptureStream::ProcessTap` metric accessors without creating an OS aggregate device (ADR 0188).
#[doc(hidden)]
pub fn mac_os_process_tap_stream_metrics_for_test(
    latency_metrics: DeviceLatencyMetrics,
    requested_buffer_frames: Option<u32>,
) -> (DeviceLatencyMetrics, u32, u32) {
    let cfg = crate::capture::CaptureSlotConfig::new("tap-test", SAMPLE_RATE_HZ, 1024);
    let pool = crate::capture::CaptureBridgePool::new(&[cfg], 128);
    let producer = pool.producer(0).expect("producer");
    let stream = simulated_process_tap(producer, latency_metrics, requested_buffer_frames);
    let _ = stream.requested_buffer_frames();
    (
        stream.latency_metrics(),
        stream.actual_buffer_frames(),
        stream.device_latency_frames(),
    )
}

pub(crate) fn simulated_process_tap(
    producer: CaptureProducer,
    latency_metrics: DeviceLatencyMetrics,
    requested_buffer_frames: Option<u32>,
) -> MacOsCaptureStream {
    unsafe extern "C" fn noop_create_tap(_desc: *mut c_void, _out: *mut AudioObjectID) -> OSStatus {
        0
    }
    unsafe extern "C" fn noop_destroy(_id: AudioObjectID) -> OSStatus {
        0
    }
    unsafe extern "C" fn noop_create_agg(
        _desc: *const c_void,
        _out: *mut AudioObjectID,
    ) -> OSStatus {
        0
    }
    MacOsCaptureStream::ProcessTap(MacOsProcessTapStream {
        tap_id: 0,
        aggregate_device_id: 0,
        ioproc_id: None,
        state: Box::new(ProcessTapCallbackState {
            producer,
            stop: Arc::new(AtomicBool::new(false)),
        }),
        fns: ProcessTapSymbols {
            create_process_tap: noop_create_tap,
            destroy_process_tap: noop_destroy,
            create_aggregate_device: noop_create_agg,
            destroy_aggregate_device: noop_destroy,
        },
        latency_metrics,
        requested_buffer_frames,
    })
}

/// Streams without an audio unit, for tests of the driver.
#[cfg(test)]
impl StreamWatch {
    pub(crate) fn lose(&self) {
        self.gate.mark_lost(LossDetection::DeviceNotAlive);
    }
}

#[cfg(test)]
impl MacOsInputStream {
    pub(crate) fn without_unit(uid: &str, producer: CaptureProducer) -> Self {
        let watch = StreamWatch::register(0, Some(uid.to_string()));
        Self {
            unit: ptr::null_mut(),
            state: Box::new(InputCallbackState {
                unit: ptr::null_mut(),
                producer,
                gate: Arc::clone(&watch.gate),
                stop: Arc::new(AtomicBool::new(false)),
                scratch: [[0.0, 0.0]; MAX_CAPTURE_FRAMES],
            }),
            watch,
            device_latency_frames: 0,
            latency_metrics: DeviceLatencyMetrics::default(),
            requested_buffer_frames: None,
        }
    }
}

#[cfg(test)]
impl MacOsOutputStream {
    pub(crate) fn without_unit(uid: &str, ring: Arc<OwnedSharedRing>) -> Self {
        let watch = StreamWatch::register(0, Some(uid.to_string()));
        Self {
            unit: ptr::null_mut(),
            state: Box::new(OutputCallbackState {
                reader: PrimedOutputRingReader::new(ring),
                gate: Arc::clone(&watch.gate),
                stop: Arc::new(AtomicBool::new(false)),
            }),
            watch,
        }
    }
}

#[cfg(test)]
impl MacOsDirectOutputDriver {
    pub(crate) fn without_unit(uid: &str, processor: DirectCallbackProcessor) -> Self {
        let watch = StreamWatch::register(0, Some(uid.to_string()));
        Self {
            unit: ptr::null_mut(),
            state: Some(Box::new(DirectOutputCallbackState {
                published: Arc::new(AtomicBool::new(true)),
                processor,
                gate: Arc::clone(&watch.gate),
                stop: Arc::new(AtomicBool::new(false)),
                fade_out_requested: Arc::new(AtomicBool::new(false)),
                fade_out_done: Arc::new(AtomicBool::new(false)),
            })),
            watch,
            device: MacOsDirectOutputDevice {
                id: 0,
                buffer_frames: None,
                rate_hz: None,
                latency_metrics: DeviceLatencyMetrics::default(),
            },
        }
    }

    pub(crate) fn run_callback(&mut self) {
        let state = self.state.as_mut().expect("running stream");
        state
            .processor
            .process_callback(None, &mut [[0.0, 0.0]; 128]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adr_0124_i1_service_restarted_listener_increments_generation_monotonically() {
        ensure_service_restarted_listener_registered();
        ensure_service_restarted_listener_registered();

        let before = coreaudio_service_restart_generation();
        let status = unsafe {
            service_restarted_listener_proc(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                0,
                ptr::null(),
                ptr::null_mut(),
            )
        };
        assert_eq!(status, 0);
        let after = coreaudio_service_restart_generation();
        assert_eq!(after, before + 1);
    }

    #[test]
    fn adr_0124_i4_a3_wait_for_default_output_device_returns_none_after_50_attempts() {
        let mut probes = 0usize;
        let mut sleeps = 0usize;
        let res = wait_for_default_output_device_with(
            COREAUDIO_RESTART_WAIT_MAX_ATTEMPTS,
            || {
                probes += 1;
                None
            },
            || {
                sleeps += 1;
            },
        );
        assert_eq!(res, None);
        assert_eq!(probes, 50);
        assert_eq!(sleeps, 49);
    }

    #[test]
    fn adr_0124_i4_a3_wait_for_default_output_device_stops_immediately_on_third_attempt() {
        let mut probes = 0usize;
        let mut sleeps = 0usize;
        let res = wait_for_default_output_device_with(
            COREAUDIO_RESTART_WAIT_MAX_ATTEMPTS,
            || {
                probes += 1;
                if probes == 3 {
                    Some("BuiltInSpeakerDevice".to_string())
                } else {
                    None
                }
            },
            || {
                sleeps += 1;
            },
        );
        assert_eq!(res.as_deref(), Some("BuiltInSpeakerDevice"));
        assert_eq!(probes, 3);
        assert_eq!(sleeps, 2);
    }

    /// Runs `open_excluding_own_process_with` against scripted process-object answers (the last
    /// one repeats) and returns the result, the IDs passed to `open`, and the sleep count.
    fn run_own_process_open(
        answers: &[Option<AudioObjectID>],
        generations: &[u64],
    ) -> (
        Result<AudioObjectID, EngineError>,
        Vec<AudioObjectID>,
        usize,
    ) {
        let mut answers_left = answers.iter().copied();
        let last_answer = answers.last().copied().flatten();
        let mut generations_left = generations.iter().copied();
        let last_generation = generations.last().copied().unwrap_or(0);
        let mut opened = Vec::new();
        let mut sleeps = 0usize;
        let res = open_excluding_own_process_with(
            OWN_PROCESS_OBJECT_MAX_ATTEMPTS,
            || answers_left.next().unwrap_or(last_answer),
            || generations_left.next().unwrap_or(last_generation),
            |own| {
                opened.push(own);
                Ok(own)
            },
            || sleeps += 1,
        );
        (res, opened, sleeps)
    }

    #[test]
    fn system_audio_tap_waits_until_own_process_object_is_known() {
        let (res, opened, sleeps) = run_own_process_open(&[None, None, Some(215)], &[]);
        assert_eq!(res.expect("opened"), 215);
        assert_eq!(opened, [215], "no tap may be opened before the ID is known");
        assert_eq!(sleeps, 2);
    }

    #[test]
    fn system_audio_tap_is_never_opened_when_own_process_object_stays_unknown() {
        let (res, opened, sleeps) = run_own_process_open(&[None], &[]);
        assert!(opened.is_empty(), "opened without exclusion: {opened:?}");
        assert_eq!(sleeps, OWN_PROCESS_OBJECT_MAX_ATTEMPTS - 1);
        let message = res.expect_err("must fail closed").to_string();
        assert!(
            message.contains("own CoreAudio process object"),
            "{message}"
        );
        assert_eq!(
            crate::engine::classify_fault_reason(&message, false),
            crate::engine::FaultReasonKind::StreamOpenFailed
        );
    }

    #[test]
    fn system_audio_tap_is_reopened_when_own_process_object_changes_while_opening() {
        let (res, opened, _) = run_own_process_open(&[Some(215), Some(90)], &[]);
        assert_eq!(res.expect("opened"), 90);
        assert_eq!(opened, [215, 90]);
    }

    #[test]
    fn system_audio_tap_is_reopened_when_coreaudiod_restarts_while_opening() {
        // The new `coreaudiod` may hand out the same ID, so the generation decides as well.
        let (res, opened, _) = run_own_process_open(&[Some(215)], &[3, 4]);
        assert_eq!(res.expect("opened"), 215);
        assert_eq!(opened, [215, 215]);
    }

    #[test]
    fn system_audio_tap_open_error_is_returned_without_retry_when_process_is_unchanged() {
        let mut opens = 0usize;
        let res: Result<(), _> = open_excluding_own_process_with(
            OWN_PROCESS_OBJECT_MAX_ATTEMPTS,
            || Some(215),
            || 0,
            |_| {
                opens += 1;
                Err(EngineError::Ipc("tap failed".to_string()))
            },
            || panic!("must not wait"),
        );
        assert!(res.expect_err("error").to_string().contains("tap failed"));
        assert_eq!(opens, 1);
    }

    #[test]
    fn adr0157_i5_a3_audio_buffer_validation_rejects_invalid_bounds_and_alignment() {
        let mut backing = [0.0f32; 8];
        let valid_ptr = backing.as_mut_ptr().cast::<c_void>();
        // Misalign by 1 byte from an aligned f32 pointer.
        let unaligned_ptr = unsafe { valid_ptr.cast::<u8>().add(1).cast::<c_void>() };

        // 1. Null pointer -> None
        let null_buf = AudioBuffer {
            number_channels: 2,
            data_byte_size: 16,
            data: ptr::null_mut(),
        };
        assert_eq!(validate_stereo_f32_output_buffer(&null_buf, 1), None);

        // 2. Unaligned pointer -> None
        let unaligned_buf = AudioBuffer {
            number_channels: 2,
            data_byte_size: 16,
            data: unaligned_ptr,
        };
        assert_eq!(validate_stereo_f32_output_buffer(&unaligned_buf, 1), None);

        // 3. Wrong channel count -> None
        let mono_buf = AudioBuffer {
            number_channels: 1,
            data_byte_size: 16,
            data: valid_ptr,
        };
        assert_eq!(validate_stereo_f32_output_buffer(&mono_buf, 1), None);

        // 4. Zero requested frames -> None
        let valid_buf = AudioBuffer {
            number_channels: 2,
            data_byte_size: 8,
            data: valid_ptr,
        };
        assert_eq!(validate_stereo_f32_output_buffer(&valid_buf, 0), None);

        // 5. Insufficient byte size (4 bytes for 1 stereo frame, needs 8) -> None
        let short_buf = AudioBuffer {
            number_channels: 2,
            data_byte_size: 4,
            data: valid_ptr,
        };
        assert_eq!(validate_stereo_f32_output_buffer(&short_buf, 1), None);

        // 6. Exact boundary (8 bytes for 1 stereo frame = 2 f32 samples) -> Some(2)
        assert_eq!(validate_stereo_f32_output_buffer(&valid_buf, 1), Some(2));
    }

    #[test]
    fn adr0157_i5_a3_output_render_callback_returns_safely_on_invalid_buffer_list() {
        let ring = Arc::new(OwnedSharedRing::new(256));
        let mut state = Box::new(OutputCallbackState {
            reader: PrimedOutputRingReader::new(ring),
            gate: Arc::new(DeviceGate::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
        });
        let ref_con = (&mut *state as *mut OutputCallbackState).cast::<c_void>();

        let mut backing = [0.75_f32; 8];
        let valid_ptr = backing.as_mut_ptr().cast::<c_void>();
        let unaligned_ptr = unsafe { valid_ptr.cast::<u8>().add(1).cast::<c_void>() };

        unsafe {
            // Null AudioBufferList -> early return 0
            assert_eq!(
                output_render_callback(
                    ref_con,
                    ptr::null_mut(),
                    ptr::null(),
                    0,
                    2,
                    ptr::null_mut(),
                ),
                0
            );

            // Zero buffers -> early return 0
            let mut empty_abl = AudioBufferList {
                number_buffers: 0,
                buffers: [AudioBuffer {
                    number_channels: 2,
                    data_byte_size: 16,
                    data: valid_ptr,
                }],
            };
            assert_eq!(
                output_render_callback(
                    ref_con,
                    ptr::null_mut(),
                    ptr::null(),
                    0,
                    2,
                    &raw mut empty_abl,
                ),
                0
            );

            // Invalid/out-of-bounds buffer cases (null, unaligned, mono, zero frames, short byte size)
            let invalid_cases = [
                (
                    AudioBuffer {
                        number_channels: 2,
                        data_byte_size: 16,
                        data: ptr::null_mut(),
                    },
                    2u32,
                ),
                (
                    AudioBuffer {
                        number_channels: 2,
                        data_byte_size: 16,
                        data: unaligned_ptr,
                    },
                    2u32,
                ),
                (
                    AudioBuffer {
                        number_channels: 1,
                        data_byte_size: 16,
                        data: valid_ptr,
                    },
                    2u32,
                ),
                (
                    AudioBuffer {
                        number_channels: 2,
                        data_byte_size: 16,
                        data: valid_ptr,
                    },
                    0u32,
                ),
                (
                    AudioBuffer {
                        number_channels: 2,
                        data_byte_size: 8,
                        data: valid_ptr,
                    },
                    2u32,
                ),
            ];
            for (buf, frames) in invalid_cases {
                let mut abl = AudioBufferList {
                    number_buffers: 1,
                    buffers: [buf],
                };
                assert_eq!(
                    output_render_callback(
                        ref_con,
                        ptr::null_mut(),
                        ptr::null(),
                        0,
                        frames,
                        &raw mut abl,
                    ),
                    0
                );
            }
        }

        // None of the invalid callbacks may touch the backing buffer.
        assert!(backing.iter().all(|&s| (s - 0.75).abs() < f32::EPSILON));
    }

    /// Runs `render` on a 128-frame stereo buffer filled with a marker value.
    fn render_128_frames(
        render: unsafe extern "C" fn(
            *mut c_void,
            *mut u32,
            *const c_void,
            u32,
            u32,
            *mut AudioBufferList,
        ) -> OSStatus,
        ref_con: *mut c_void,
        samples: &mut [f32; 256],
    ) {
        samples.fill(0.75);
        let mut abl = AudioBufferList {
            number_buffers: 1,
            buffers: [AudioBuffer {
                number_channels: 2,
                data_byte_size: size_of::<[f32; 256]>() as u32,
                data: samples.as_mut_ptr().cast::<c_void>(),
            }],
        };
        let status = unsafe { render(ref_con, ptr::null_mut(), ptr::null(), 0, 128, &raw mut abl) };
        assert_eq!(status, 0);
    }

    /// Shared memory that feeds a constant tone from a virtual input to the master output and to
    /// a virtual output.
    struct ToneArena {
        arena: Arc<crate::backend::ShmArena>,
        path: std::path::PathBuf,
    }

    impl Drop for ToneArena {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    impl ToneArena {
        fn open(name: &str) -> (Self, DirectCallbackProcessor) {
            use crate::backend::{
                AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend,
                ShmArena, VirtualDeviceSpec,
            };
            use crate::config::{
                InputDevice, InputSourceKind, MixerSend, OutputDevice, OutputTargetKind, SendTap,
                VoxidConfig,
            };
            use crate::engine::{AudioEngineRuntime, RuntimeMode};
            use crate::telemetry::IoClockMode;

            let path = std::env::temp_dir().join(format!("vx259-{name}-{}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            let mut backend = MacOsShmAudioBackend::open_file(&path).unwrap();
            for (id, name, direction) in [
                (0, "Tone", DeviceDirection::Input),
                (1, "Stream", DeviceDirection::Output),
            ] {
                backend
                    .add_device(VirtualDeviceSpec {
                        id: DeviceId(id),
                        name: name.to_string(),
                        direction,
                        format: AudioFormat::stereo_48khz(128),
                        enabled: true,
                    })
                    .unwrap();
            }

            let mut cfg = VoxidConfig::default();
            let mut tone = InputDevice::new("tone", "Tone");
            tone.source_kind = InputSourceKind::Virtual;
            cfg.inputs.push(tone);
            for (id, kind) in [
                ("speakers", OutputTargetKind::PhysicalDevice),
                ("stream", OutputTargetKind::Virtual),
            ] {
                let mut out = OutputDevice::new(id, id);
                out.target_kind = kind;
                cfg.outputs.push(out);
                cfg.sends.push(MixerSend {
                    input_id: "tone".to_string(),
                    output_id: id.to_string(),
                    level_db: 0.0,
                    tap: SendTap::PostFader,
                    enabled: true,
                });
            }
            let graph =
                AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
                    .unwrap()
                    .into_graph();
            let arena = Arc::new(ShmArena::open_existing_file(&path).unwrap());
            let mut processor = DirectCallbackProcessor::from_config(
                graph,
                &cfg,
                128,
                IoClockMode::OutputCallbackDirect,
            );
            processor.set_virtual_shm_arena(
                Arc::clone(&arena),
                &crate::engine::VirtualSlotTable::default().assign(&cfg),
                &cfg,
            );
            (Self { arena, path }, processor)
        }

        fn write_tone(&self) {
            assert_eq!(self.arena.slot(0).unwrap().write_frames(&[0.5; 256]), 128);
        }

        /// Whether the virtual output got sound since the last call.
        fn stream_has_sound(&self) -> bool {
            let mut samples = [0.0_f32; 256];
            let slot = self
                .arena
                .slot(crate::backend::SHM_ARENA_INPUT_SLOTS)
                .unwrap();
            let _ = slot.read_frames_or_silence(&mut samples);
            samples.iter().any(|&s| s.abs() > 1e-4)
        }
    }

    fn direct_output_state(processor: DirectCallbackProcessor) -> Box<DirectOutputCallbackState> {
        Box::new(DirectOutputCallbackState {
            published: Arc::new(AtomicBool::new(true)),
            processor,
            gate: Arc::new(DeviceGate::new(7)),
            stop: Arc::new(AtomicBool::new(false)),
            fade_out_requested: Arc::new(AtomicBool::new(false)),
            fade_out_done: Arc::new(AtomicBool::new(false)),
        })
    }

    #[test]
    fn adr0259_i3_i5_lost_output_is_silent_while_the_graph_runs() {
        let (shm, processor) = ToneArena::open("i3-i5");
        let mut state = direct_output_state(processor);
        let ref_con = (&raw mut *state).cast::<c_void>();
        let mut samples = [0.0_f32; 256];

        let mut speakers_had_sound = false;
        for _ in 0..8 {
            shm.write_tone();
            render_128_frames(direct_output_render_callback, ref_con, &mut samples);
            speakers_had_sound = samples.iter().any(|&s| s.abs() > 1e-4);
            let _ = shm.stream_has_sound();
        }
        assert!(speakers_had_sound, "the tone plays before the loss");

        state.gate.mark_lost(LossDetection::DeviceNotAlive);
        for _ in 0..8 {
            let callbacks = state.processor.callbacks_processed();
            shm.write_tone();
            render_128_frames(direct_output_render_callback, ref_con, &mut samples);
            assert_eq!(samples, [0.0; 256], "no sound may reach another device");
            assert_eq!(state.processor.callbacks_processed(), callbacks + 1);
            assert!(shm.stream_has_sound(), "the virtual output keeps running");
        }
    }

    fn input_state() -> (Box<InputCallbackState>, crate::capture::CaptureBridgePool) {
        let slot = crate::capture::CaptureSlotConfig::new("mic", SAMPLE_RATE_HZ, 1024);
        let pool = crate::capture::CaptureBridgePool::new(&[slot], 128);
        let state = Box::new(InputCallbackState {
            unit: ptr::null_mut(),
            producer: pool.producer(0).unwrap(),
            gate: Arc::new(DeviceGate::new(7)),
            stop: Arc::new(AtomicBool::new(false)),
            scratch: [[0.5, 0.5]; MAX_CAPTURE_FRAMES],
        });
        (state, pool)
    }

    fn full_duplex_state(processor: DirectCallbackProcessor) -> Box<FullDuplexCallbackState> {
        Box::new(FullDuplexCallbackState {
            unit: ptr::null_mut(),
            processor,
            gate: Arc::new(DeviceGate::new(7)),
            stop: Arc::new(AtomicBool::new(false)),
            fade_out_requested: Arc::new(AtomicBool::new(false)),
            fade_out_done: Arc::new(AtomicBool::new(false)),
            render_error_count: Arc::new(AtomicU64::new(0)),
            last_render_status: Arc::new(std::sync::atomic::AtomicI32::new(0)),
            input_scratch: [[0.5, 0.5]; MAX_CAPTURE_FRAMES],
        })
    }

    fn extra_output_state(ring: &Arc<OwnedSharedRing>) -> Box<OutputCallbackState> {
        Box::new(OutputCallbackState {
            reader: PrimedOutputRingReader::new(Arc::clone(ring)),
            gate: Arc::new(DeviceGate::new(7)),
            stop: Arc::new(AtomicBool::new(false)),
        })
    }

    #[test]
    fn adr0259_i3_i4_extra_output_input_and_full_duplex_are_gated() {
        let mut samples = [0.0_f32; 256];

        let ring = Arc::new(OwnedSharedRing::new(65_536));
        let mut extra = extra_output_state(&ring);
        let ref_con = (&raw mut *extra).cast::<c_void>();
        let mut extra_had_sound = false;
        for _ in 0..80 {
            ring.as_view().write_frames(&[0.5; 256]);
            render_128_frames(output_render_callback, ref_con, &mut samples);
            extra_had_sound |= samples.iter().any(|&s| s.abs() > 1e-4);
        }
        assert!(extra_had_sound, "the extra output plays before the loss");
        extra.gate.mark_lost(LossDetection::CurrentDeviceChanged);
        ring.as_view().write_frames(&[0.5; 256]);
        render_128_frames(output_render_callback, ref_con, &mut samples);
        assert_eq!(samples, [0.0; 256]);

        let (input, pool) = input_state();
        input.deliver_captured(128);
        let before = pool.slot_available_frames(0).unwrap();
        assert!(before > 0, "frames arrive before the loss");
        input.gate.mark_lost(LossDetection::DeviceNotAlive);
        input.deliver_captured(128);
        assert_eq!(pool.slot_available_frames(0), Some(before));

        let (shm, processor) = ToneArena::open("i3-duplex");
        let mut duplex = full_duplex_state(processor);
        let ref_con = (&raw mut *duplex).cast::<c_void>();
        duplex.gate.mark_lost(LossDetection::DeviceNotAlive);
        for _ in 0..8 {
            shm.write_tone();
            render_128_frames(full_duplex_render_callback, ref_con, &mut samples);
            assert_eq!(samples, [0.0; 256]);
        }
        assert_eq!(duplex.input_scratch[..128], [[0.0, 0.0]; 128]);
        assert_eq!(duplex.processor.callbacks_processed(), 8);
        assert!(shm.stream_has_sound(), "the virtual output keeps running");
        assert_eq!(
            duplex.render_error_count.load(Ordering::Relaxed),
            0,
            "a lost device is not asked for input"
        );
    }

    #[test]
    fn adr0259_i6_a2_gated_callbacks_do_not_allocate() {
        use crate::profiler::alloc::{
            reset_thread_counters, set_thread_counting, thread_alloc_count, thread_dealloc_count,
        };

        let mut samples = [0.0_f32; 256];
        let (shm, processor) = ToneArena::open("i6-direct");
        let mut direct = direct_output_state(processor);
        let (_duplex_shm, processor) = ToneArena::open("i6-duplex");
        let mut duplex = full_duplex_state(processor);
        let ring = Arc::new(OwnedSharedRing::new(65_536));
        let mut extra = extra_output_state(&ring);
        let (input, _pool) = input_state();
        let gates = [&direct.gate, &duplex.gate, &extra.gate, &input.gate].map(Arc::clone);
        let direct_ref = (&raw mut *direct).cast::<c_void>();
        let duplex_ref = (&raw mut *duplex).cast::<c_void>();
        let extra_ref = (&raw mut *extra).cast::<c_void>();
        let mut run_callbacks = || {
            shm.write_tone();
            ring.as_view().write_frames(&[0.5; 256]);
            render_128_frames(direct_output_render_callback, direct_ref, &mut samples);
            render_128_frames(full_duplex_render_callback, duplex_ref, &mut samples);
            render_128_frames(output_render_callback, extra_ref, &mut samples);
            input.deliver_captured(128);
        };
        run_callbacks();

        for lost in [false, true] {
            if lost {
                for gate in &gates {
                    gate.mark_lost(LossDetection::DeviceNotAlive);
                }
            }
            reset_thread_counters();
            set_thread_counting(true);
            for _ in 0..32 {
                run_callbacks();
            }
            set_thread_counting(false);
            assert_eq!(
                (thread_alloc_count(), thread_dealloc_count()),
                (0, 0),
                "lost={lost}"
            );
        }
        // The counter itself works.
        reset_thread_counters();
        set_thread_counting(true);
        drop(std::hint::black_box(Box::new(1_u8)));
        set_thread_counting(false);
        assert_eq!(thread_alloc_count(), 1);
    }

    /// Device state chosen by the test.
    struct FakeDeviceState {
        alive: Option<bool>,
        current: Option<AudioObjectID>,
    }

    impl DeviceStateQuery for FakeDeviceState {
        fn is_alive(&self, _device: AudioObjectID) -> Option<bool> {
            self.alive
        }

        fn current_device(&self, _unit: AudioUnit) -> Option<AudioObjectID> {
            self.current
        }
    }

    /// A watched stream on a made-up device and audio unit. The watch itself does not know the
    /// unit, so it never gives it to CoreAudio.
    #[test]
    fn validated_identity_requires_the_model_and_manufacturer() {
        let model = "FOSTEX USB AUDIO HP-A4:1019:0011";
        assert!(is_validated_output_model(Some(model), Some("FOSTEX")));
        assert!(!is_validated_output_model(Some(model), None));
        assert!(!is_validated_output_model(Some(model), Some("other")));
        assert!(!is_validated_output_model(Some("HP-A4"), Some("FOSTEX")));
    }

    #[test]
    fn validated_cycle_property_handles_failures_and_recycled_device_id() {
        use std::cell::Cell;
        struct Property {
            value: Cell<f32>,
            settable: bool,
            fail_get: Cell<bool>,
            fail_set: Cell<bool>,
            mismatch: Cell<bool>,
            writes: Cell<u32>,
        }
        impl CoreAudioPropertyDispatch for Property {
            fn is_property_settable(&self, _: u32, selector: u32, _: u32, _: u32) -> bool {
                assert_eq!(selector, u32::from_be_bytes(*b"ncyc"));
                self.settable
            }
            fn get_u32_property(&self, _: u32, _: u32, _: u32, _: u32) -> Result<u32, i32> {
                if self.fail_get.get() {
                    Err(-1)
                } else {
                    Ok(self.value.get().to_bits())
                }
            }
            fn set_u32_property(
                &self,
                _: u32,
                _: u32,
                _: u32,
                _: u32,
                value: u32,
            ) -> Result<(), i32> {
                self.writes.set(self.writes.get() + 1);
                self.value.set(if self.mismatch.get() {
                    0.25
                } else {
                    f32::from_bits(value)
                });
                if self.fail_set.get() { Err(-2) } else { Ok(()) }
            }
        }
        let mut property = Property {
            value: Cell::new(1.0),
            settable: false,
            fail_get: Cell::new(false),
            fail_set: Cell::new(false),
            mismatch: Cell::new(false),
            writes: Cell::new(0),
        };
        let prepare =
            |p: &Property| MacOsCycleUsage::prepare_with(p, 7, "device".into(), Some("device"));
        assert!(prepare(&property).is_err());
        property.settable = true;
        property.fail_get.set(true);
        assert!(prepare(&property).is_err());
        assert_eq!(property.writes.get(), 0);
        property.fail_get.set(false);
        for (fail_set, mismatch) in [(true, false), (false, true), (false, false)] {
            let mut guard = prepare(&property).unwrap();
            property.fail_set.set(fail_set);
            property.mismatch.set(mismatch);
            assert_eq!(
                guard.activate_with(&property, Some("device")).is_ok(),
                !fail_set && !mismatch
            );
            assert!(guard.changed);
            let writes = property.writes.get();
            assert!(guard.restore_with(&property, Some("replacement")).is_err());
            assert!(guard.restore_with(&property, None).is_err());
            assert_eq!(property.writes.get(), writes);
            property.fail_set.set(false);
            property.mismatch.set(true);
            assert!(guard.restore_with(&property, Some("device")).is_err());
            property.mismatch.set(false);
            guard.restore_with(&property, Some("device")).unwrap();
            assert_eq!(property.value.get(), 1.0);
            assert!(!guard.changed);
        }
    }

    fn with_fake_stream(device: AudioObjectID, unit: usize, test: impl FnOnce(&StreamWatch)) {
        let watch = StreamWatch::register(device, Some(format!("uid-{device}")));
        watch.publish_unit(ptr::without_provenance_mut(unit));
        test(&watch);
    }

    #[test]
    fn adr0259_i1_each_notification_and_the_check_mark_the_loss() {
        const DEVICE: AudioObjectID = 0xFFFF_0001;
        const UNIT: usize = 0x2590_0010;
        let unit: AudioUnit = ptr::without_provenance_mut(UNIT);
        let state = |alive, current| FakeDeviceState { alive, current };
        let healthy = state(Some(true), Some(DEVICE));

        with_fake_stream(DEVICE, UNIT, |watch| {
            handle_device_alive_changed(&healthy, DEVICE);
            handle_current_device_changed(&healthy, unit);
            check_current_device(&healthy, unit, &watch.gate, LossDetection::PeriodicCheck);
            assert_eq!(watch.loss(), None);
            assert!(watch.confirm_device(&healthy).is_ok());
            // Notifications of other streams do not matter.
            handle_device_alive_changed(&state(Some(false), None), DEVICE + 1);
            assert_eq!(watch.loss(), None);
        });
        for alive in [Some(false), None] {
            with_fake_stream(DEVICE, UNIT, |watch| {
                handle_device_alive_changed(&state(alive, Some(DEVICE)), DEVICE);
                assert_eq!(watch.loss(), Some(LossDetection::DeviceNotAlive));
            });
        }
        for current in [Some(DEVICE + 1), None] {
            with_fake_stream(DEVICE, UNIT, |watch| {
                handle_current_device_changed(&state(Some(true), current), unit);
                assert_eq!(watch.loss(), Some(LossDetection::CurrentDeviceChanged));
            });
            // No notification arrives at all.
            with_fake_stream(DEVICE, UNIT, |watch| {
                check_current_device(
                    &state(Some(true), current),
                    unit,
                    &watch.gate,
                    LossDetection::PeriodicCheck,
                );
                assert_eq!(watch.loss(), Some(LossDetection::PeriodicCheck));
            });
        }
        // The device goes away while the stream opens.
        for query in [
            state(Some(false), Some(DEVICE)),
            state(Some(true), Some(DEVICE + 1)),
        ] {
            with_fake_stream(DEVICE, UNIT, |watch| {
                let err = watch.confirm_device(&query).unwrap_err().to_string();
                assert_eq!(
                    crate::engine::classify_fault_reason(&err, false),
                    crate::engine::FaultReasonKind::DeviceNotFound,
                    "{err}"
                );
            });
        }
    }

    #[test]
    fn adr0259_i2_gate_stays_lost_and_is_not_inherited() {
        const DEVICE: AudioObjectID = 0xFFFF_0002;
        const REOPENED: AudioObjectID = 0xFFFF_0003;
        const UNIT: usize = 0x2590_0020;
        let unit: AudioUnit = ptr::without_provenance_mut(UNIT);
        let state = |alive, current| FakeDeviceState {
            alive: Some(alive),
            current: Some(current),
        };

        with_fake_stream(DEVICE, UNIT, |watch| {
            handle_device_alive_changed(&state(false, DEVICE), DEVICE);
            // The device seems to be back, and the first detection stays recorded.
            handle_device_alive_changed(&state(true, DEVICE), DEVICE);
            handle_current_device_changed(&state(true, DEVICE + 9), unit);
            assert_eq!(watch.loss(), Some(LossDetection::DeviceNotAlive));
        });
        // The device returns with a new number; the old notifications arrive afterwards, even
        // when the audio unit got the same address.
        with_fake_stream(REOPENED, UNIT, |watch| {
            handle_device_alive_changed(&state(false, DEVICE), DEVICE);
            handle_current_device_changed(&state(true, REOPENED), unit);
            assert_eq!(watch.loss(), None);
        });
        assert!(watched_gates(|s| s.unit == UNIT).is_empty());
    }

    #[test]
    fn adr0188_i1_a1_full_duplex_configures_buffer_size_once_per_device() {
        let mut configure_calls = 0usize;
        let mut query_calls = 0usize;
        let merged = configure_full_duplex_metrics_with(
            42,
            256,
            |dev_id, frames, is_input| {
                configure_calls += 1;
                assert_eq!(dev_id, 42);
                assert_eq!(frames, 256);
                assert!(!is_input, "output configure must pass is_input = false");
                DeviceLatencyMetrics {
                    actual_buffer_frames: 256,
                    device_latency_frames: 36,
                    safety_offset_frames: 12,
                    ..Default::default()
                }
            },
            |dev_id, is_input| {
                query_calls += 1;
                assert_eq!(dev_id, 42);
                assert!(is_input, "input latency query must pass is_input = true");
                (48, 16)
            },
        );
        assert_eq!(configure_calls, 1);
        assert_eq!(query_calls, 1);
        assert_eq!(merged.actual_buffer_frames, 256);
        assert_eq!(merged.device_latency_frames, 36);
        assert_eq!(merged.safety_offset_frames, 12);
        assert_eq!(merged.input_device_latency_frames, 48);

        // ADR 0023 safety contract for invalid AudioObjectID (0 and u32::MAX).
        for bad_id in [0, u32::MAX] {
            let (lat, safety) = query_device_latency_for_scope(bad_id, true);
            let _ = (lat, safety);
            let ro = query_device_buffer_and_latency_metrics(bad_id, true);
            let cfg = configure_device_buffer_and_query_metrics(bad_id, 64, false);
            let fd = configure_full_duplex_metrics_with(
                bad_id,
                64,
                configure_device_buffer_and_query_metrics,
                query_device_latency_for_scope,
            );
            if bad_id == 0 {
                assert_eq!((lat, safety), (0, 0));
                assert_eq!(ro, DeviceLatencyMetrics::default());
                assert_eq!(cfg.actual_buffer_frames, 64);
                assert_eq!(fd.actual_buffer_frames, 64);
                assert_eq!(fd.input_device_latency_frames, 0);
            } else {
                assert!(cfg.actual_buffer_frames >= 1);
                assert!(fd.actual_buffer_frames >= 1);
            }
        }
    }

    #[test]
    fn adr0188_i3_a3_primed_output_ring_reader_underrun_fade_and_odd_len() {
        let ring = Arc::new(OwnedSharedRing::new(4096));
        ring.reset(true);
        let mut reader = PrimedOutputRingReader::new(Arc::clone(&ring));

        // Empty and odd-length slice safety before and after priming.
        let mut empty: [f32; 0] = [];
        reader.read_interleaved(&mut empty);
        let mut odd_before = [0.5_f32; 3];
        reader.read_interleaved(&mut odd_before);
        assert_eq!(odd_before, [0.0, 0.0, 0.0]);

        // Prime and settle the 10 ms (480 sample) prime_fade.
        let block_frames = 128;
        let dc_block = vec![0.8_f32; block_frames * 2];
        for _ in 0..8 {
            assert_eq!(ring.as_view().write_frames(&dc_block), block_frames);
        }
        let mut dst = vec![0.0_f32; block_frames * 2];
        for _ in 0..6 {
            reader.read_interleaved(&mut dst);
        }
        assert!(
            (dst[(block_frames - 1) * 2] - 0.8).abs() < 1e-5,
            "prime_fade must be settled at 0.8"
        );

        // Partial underrun (64 frames available out of 128).
        let mut trace = vec![0.8_f32];
        let mut partial_out = vec![0.0_f32; block_frames * 2];
        reader.read_interleaved(&mut partial_out); // consumes 256 -> wait, 8*128 - 6*128 = 256 left
        reader.read_interleaved(&mut partial_out); // drains remaining 128 -> ring empty
        assert_eq!(ring.as_view().write_frames(&vec![0.8_f32; 64 * 2]), 64);
        reader.read_interleaved(&mut partial_out); // 64 real + 64 fade-out
        for f in 0..block_frames {
            trace.push(partial_out[f * 2]);
        }

        // Mid-fade recovery (write 32 frames while underrun_fade_out_pos == 64 < 144).
        assert_eq!(ring.as_view().write_frames(&vec![0.8_f32; 32 * 2]), 32);
        let mut mid_rec = vec![0.0_f32; block_frames * 2];
        reader.read_interleaved(&mut mid_rec);
        for f in 0..block_frames {
            trace.push(mid_rec[f * 2]);
        }

        // Continued full underrun until fade-out finishes strictly at 0.0.
        let mut full_underrun = vec![0.0_f32; block_frames * 2];
        for _ in 0..3 {
            reader.read_interleaved(&mut full_underrun);
            for f in 0..block_frames {
                trace.push(full_underrun[f * 2]);
            }
        }
        assert!(
            full_underrun.iter().all(|&s| s == 0.0),
            "after fade-out completes, output must be strictly 0.0"
        );

        // Recovery after full fade-out completion.
        assert_eq!(ring.as_view().write_frames(&vec![0.8_f32; 256 * 2]), 256);
        let mut rec_after = vec![0.0_f32; block_frames * 2];
        reader.read_interleaved(&mut rec_after);
        for f in 0..block_frames {
            trace.push(rec_after[f * 2]);
        }
        reader.read_interleaved(&mut rec_after);
        for f in 0..block_frames {
            trace.push(rec_after[f * 2]);
        }
        assert!(
            (rec_after[(block_frames - 1) * 2] - 0.8).abs() < 1e-5,
            "recovery must return cleanly to 0.8"
        );

        // Check max adjacent sample delta <= 0.02 across every boundary.
        let max_delta = trace
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_delta <= 0.02,
            "max adjacent sample delta {max_delta} exceeded 0.02"
        );

        // Odd-length slice after priming must zero trailing sample without panicking.
        let mut odd_after = [0.9_f32; 3];
        assert_eq!(ring.as_view().write_frames(&[0.4_f32, 0.4_f32]), 1);
        reader.read_interleaved(&mut odd_after);
        assert_eq!(odd_after[2], 0.0);
    }
}
