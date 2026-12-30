//! macOS `AudioServerPlugInDriverInterface` C-ABI vtable and factory symbol.
//!
//! CoreAudio property dispatch, automatic shared-memory attachment, and lock-free
//! real-time `DoIOOperation` (docs/adr/0050-sync-virtual-device-name-to-os.md,
//! docs/adr/0106-sync-virtual-devices-to-macos-hal-driver.md).

use core::ffi::c_void;
use core::mem::{offset_of, size_of};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::HalDriverState;
use voxid_shm::{
    CHANNELS, DeviceDirection, DeviceId, RealtimeAudioSlice, SAMPLE_RATE_HZ, SHM_ARENA_INPUT_SLOTS,
    SHM_ARENA_MAGIC, SHM_ARENA_NAME, SHM_ARENA_OUTPUT_SLOTS, SHM_ARENA_TOTAL_SLOTS,
    SHM_DEVICE_NAME_MAX_BYTES, SHM_FILE_FALLBACK_PATH, ShmArena, ShmArenaLayout,
    truncate_utf8_bytes,
};
use voxid_shm::{DRIVER_BUNDLE_ID, SHM_PROTOCOL_VERSION};

pub type OSStatus = i32;
pub type HRESULT = i32;
pub type ULONG = u32;
pub type UInt32 = u32;
pub type UInt64 = u64;
pub type Float64 = f64;
pub type Boolean = u8;
pub type AudioObjectID = UInt32;
#[allow(non_camel_case_types)]
pub type pid_t = i32;

pub const K_AUDIO_HARDWARE_NO_ERROR: OSStatus = 0;
pub const K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR: OSStatus = 0x7768_6F3F; // 'who?'
pub const K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR: OSStatus = 0x2173_697A; // '!siz'
pub const K_AUDIO_HARDWARE_BAD_OBJECT_ERROR: OSStatus = 0x216F_626A; // '!obj'
pub const K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR: OSStatus = 0x756E_6F70; // 'unop'
/// CoreAudio `kAudioDeviceUnsupportedFormatError` (`'!dat'`).
pub const K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR: OSStatus = 0x2164_6174;
pub const S_OK: HRESULT = 0;
pub const E_NOINTERFACE: HRESULT = -2_147_467_262;

pub const K_AUDIO_OBJECT_UNKNOWN: AudioObjectID = 0;
pub const K_AUDIO_OBJECT_PLUGIN_OBJECT: AudioObjectID = 1;
pub const K_VOXID_INPUT_DEVICE_ID_BASE: AudioObjectID = 100;
pub const K_VOXID_INPUT_STREAM_ID_BASE: AudioObjectID = 200;
pub const K_VOXID_OUTPUT_DEVICE_ID_BASE: AudioObjectID = 1000;
pub const K_VOXID_OUTPUT_STREAM_ID_BASE: AudioObjectID = 1100;

// CoreAudio scopes & elements
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: UInt32 = u32::from_be_bytes(*b"glob");
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT: UInt32 = u32::from_be_bytes(*b"inpt");
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: UInt32 = u32::from_be_bytes(*b"outp");
pub const K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD: UInt32 = u32::from_be_bytes(*b"****");
pub const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: UInt32 = 0;
pub const K_AUDIO_OBJECT_PROPERTY_ELEMENT_WILDCARD: UInt32 = 0xFFFF_FFFF;

pub const K_AUDIO_SERVER_PLUGIN_TYPE_UUID: [u8; 16] = [
    0x44, 0x3A, 0xBA, 0xB8, 0xE7, 0xB3, 0x49, 0x1A, 0xB9, 0x85, 0xBE, 0xB9, 0x18, 0x70, 0x30, 0xDB,
];
pub const K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID: [u8; 16] = [
    0xEE, 0xA5, 0x77, 0x3D, 0xCC, 0x43, 0x49, 0xF1, 0x8E, 0x00, 0x8F, 0x96, 0xE7, 0xD2, 0x3B, 0x17,
];
pub const I_UNKNOWN_UUID: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];

// CoreAudio classes
pub const K_AUDIO_OBJECT_CLASS_ID: UInt32 = u32::from_be_bytes(*b"aobj");
pub const K_AUDIO_PLUGIN_CLASS_ID: UInt32 = u32::from_be_bytes(*b"aplg");
pub const K_AUDIO_DEVICE_CLASS_ID: UInt32 = u32::from_be_bytes(*b"adev");
pub const K_AUDIO_STREAM_CLASS_ID: UInt32 = u32::from_be_bytes(*b"astr");

// CoreAudio property selectors (verified against macOS SDK CoreAudio headers)
pub const K_AUDIO_OBJECT_PROPERTY_BASE_CLASS: UInt32 = u32::from_be_bytes(*b"bcls");
pub const K_AUDIO_OBJECT_PROPERTY_CLASS: UInt32 = u32::from_be_bytes(*b"clas");
pub const K_AUDIO_OBJECT_PROPERTY_OWNER: UInt32 = u32::from_be_bytes(*b"stdv");
pub const K_AUDIO_OBJECT_PROPERTY_NAME: UInt32 = u32::from_be_bytes(*b"lnam");
pub const K_AUDIO_OBJECT_PROPERTY_MANUFACTURER: UInt32 = u32::from_be_bytes(*b"lmak");
pub const K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS: UInt32 = u32::from_be_bytes(*b"ownd");
pub const K_AUDIO_OBJECT_PROPERTY_CONTROL_LIST: UInt32 = u32::from_be_bytes(*b"ctrl");

pub const K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST: UInt32 = u32::from_be_bytes(*b"dev#");
pub const K_AUDIO_PLUGIN_PROPERTY_TRANSLATE_UID_TO_DEVICE: UInt32 = u32::from_be_bytes(*b"uidd");
pub const K_AUDIO_PLUGIN_PROPERTY_RESOURCE_BUNDLE: UInt32 = u32::from_be_bytes(*b"rsrc");

/// CoreAudio `kAudioPlugInPropertyBundleID` (`'piid'`).
pub const K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID: UInt32 = u32::from_be_bytes(*b"piid");

pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING: UInt32 = u32::from_be_bytes(*b"lnam");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_UID: UInt32 = u32::from_be_bytes(*b"uid ");
pub const K_AUDIO_DEVICE_PROPERTY_MODEL_UID: UInt32 = u32::from_be_bytes(*b"muid");
pub const K_AUDIO_DEVICE_PROPERTY_MANUFACTURER: UInt32 = u32::from_be_bytes(*b"lmak");
pub const K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE: UInt32 = u32::from_be_bytes(*b"tran");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE: UInt32 = u32::from_be_bytes(*b"livn");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING: UInt32 = u32::from_be_bytes(*b"goin");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_DEVICE: UInt32 =
    u32::from_be_bytes(*b"dflt");
pub const K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_SYSTEM_DEVICE: UInt32 =
    u32::from_be_bytes(*b"sflt");
pub const K_AUDIO_DEVICE_PROPERTY_STREAMS: UInt32 = u32::from_be_bytes(*b"stm#");
pub const K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION: UInt32 = u32::from_be_bytes(*b"slay");
pub const K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE: UInt32 = u32::from_be_bytes(*b"nsrt");
pub const K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES: UInt32 =
    u32::from_be_bytes(*b"nsr#");
pub const K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET: UInt32 = u32::from_be_bytes(*b"saft");
pub const K_AUDIO_DEVICE_PROPERTY_LATENCY: UInt32 = u32::from_be_bytes(*b"ltnc");
pub const K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE: UInt32 = u32::from_be_bytes(*b"fsiz");
pub const K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE: UInt32 = u32::from_be_bytes(*b"fsz#");
pub const K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD: UInt32 = u32::from_be_bytes(*b"ring");
pub const K_AUDIO_DEVICE_PROPERTY_CLOCK_DOMAIN: UInt32 = u32::from_be_bytes(*b"clkd");
/// CoreAudio `kAudioDevicePropertyIsHidden` (`'hidn'`).
pub const K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN: UInt32 = u32::from_be_bytes(*b"hidn");
pub const K_AUDIO_DEVICE_PROPERTY_RELATED_DEVICES: UInt32 = u32::from_be_bytes(*b"akin");
pub const K_AUDIO_DEVICE_PROPERTY_ICON: UInt32 = u32::from_be_bytes(*b"icon");
pub const K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO: UInt32 =
    u32::from_be_bytes(*b"dch2");
pub const K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT: UInt32 = u32::from_be_bytes(*b"srnd");

pub const K_AUDIO_CHANNEL_LAYOUT_TAG_USE_CHANNEL_DESCRIPTIONS: UInt32 = 0;
pub const K_AUDIO_CHANNEL_LABEL_LEFT: UInt32 = 1;
pub const K_AUDIO_CHANNEL_LABEL_RIGHT: UInt32 = 2;

pub const K_AUDIO_STREAM_PROPERTY_IS_ACTIVE: UInt32 = u32::from_be_bytes(*b"sact");
pub const K_AUDIO_STREAM_PROPERTY_DIRECTION: UInt32 = u32::from_be_bytes(*b"sdir");
pub const K_AUDIO_STREAM_PROPERTY_TERMINAL_TYPE: UInt32 = u32::from_be_bytes(*b"term");
pub const K_AUDIO_STREAM_PROPERTY_STARTING_CHANNEL: UInt32 = u32::from_be_bytes(*b"schn");
pub const K_AUDIO_STREAM_PROPERTY_LATENCY: UInt32 = u32::from_be_bytes(*b"ltnc");
pub const K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT: UInt32 = u32::from_be_bytes(*b"sfmt");
pub const K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT: UInt32 = u32::from_be_bytes(*b"pft ");
pub const K_AUDIO_STREAM_PROPERTY_AVAILABLE_VIRTUAL_FORMATS: UInt32 = u32::from_be_bytes(*b"sfma");
pub const K_AUDIO_STREAM_PROPERTY_AVAILABLE_PHYSICAL_FORMATS: UInt32 = u32::from_be_bytes(*b"pfta");

pub const K_AUDIO_DEVICE_TRANSPORT_TYPE_VIRTUAL: UInt32 = u32::from_be_bytes(*b"virt");
pub const K_AUDIO_STREAM_TERMINAL_TYPE_SPEAKER: UInt32 = u32::from_be_bytes(*b"spkr");
pub const K_AUDIO_STREAM_TERMINAL_TYPE_MICROPHONE: UInt32 = u32::from_be_bytes(*b"micr");

pub const K_AUDIO_FORMAT_LINEAR_PCM: UInt32 = u32::from_be_bytes(*b"lpcm");
pub const K_AUDIO_FORMAT_FLAG_IS_FLOAT: UInt32 = 1 << 0;
pub const K_AUDIO_FORMAT_FLAG_IS_PACKED: UInt32 = 1 << 3;

pub const K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT: UInt32 = u32::from_be_bytes(*b"read");
pub const K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX: UInt32 = u32::from_be_bytes(*b"rite");

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const DEFAULT_BUFFER_FRAMES: UInt32 = 512;

/// CoreAudio `kAudioDevicePropertyZeroTimeStampPeriod` の最小要件 (>= 10923) を満たす周期。
pub const HAL_ZERO_TIME_STAMP_PERIOD: UInt32 = 16384;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: Boolean,
    ) -> *const c_void;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut i8,
        buffer_size: isize,
        encoding: u32,
    ) -> Boolean;
    fn CFUUIDGetUUIDBytes(uuid: *const c_void) -> CFUUIDBytes;
    fn CFBundleGetBundleWithIdentifier(bundle_id: *const c_void) -> *const c_void;
    fn CFBundleCopyResourceURL(
        bundle: *const c_void,
        resource_name: *const c_void,
        resource_type: *const c_void,
        sub_dir_name: *const c_void,
    ) -> *const c_void;
    fn CFRelease(cf: *const c_void);
}

/// Host callback table passed to `AudioServerPlugInDriverInterface::initialize`.
#[repr(C)]
#[derive(Default)]
pub struct AudioServerPlugInHostInterface {
    pub properties_changed: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            AudioObjectID,
            UInt32,
            *const AudioObjectPropertyAddress,
        ) -> OSStatus,
    >,
    pub copy_from_storage: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            *const c_void,
            *mut *const c_void,
        ) -> OSStatus,
    >,
    pub write_to_storage: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            *const c_void,
            *const c_void,
        ) -> OSStatus,
    >,
    pub delete_from_storage: Option<
        unsafe extern "C" fn(*mut AudioServerPlugInHostInterface, *const c_void) -> OSStatus,
    >,
    pub request_device_configuration_change: Option<
        unsafe extern "C" fn(
            *mut AudioServerPlugInHostInterface,
            AudioObjectID,
            UInt64,
            *mut c_void,
        ) -> OSStatus,
    >,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MachTimebaseInfoData {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut MachTimebaseInfoData) -> i32;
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

impl CFUUIDBytes {
    /// Constructs a [`CFUUIDBytes`] from a 16-byte big-endian UUID representation.
    #[must_use]
    pub const fn from_bytes(b: [u8; 16]) -> Self {
        Self {
            byte0: b[0],
            byte1: b[1],
            byte2: b[2],
            byte3: b[3],
            byte4: b[4],
            byte5: b[5],
            byte6: b[6],
            byte7: b[7],
            byte8: b[8],
            byte9: b[9],
            byte10: b[10],
            byte11: b[11],
            byte12: b[12],
            byte13: b[13],
            byte14: b[14],
            byte15: b[15],
        }
    }

    /// Returns the 16-byte representation of this UUID.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; 16] {
        [
            self.byte0,
            self.byte1,
            self.byte2,
            self.byte3,
            self.byte4,
            self.byte5,
            self.byte6,
            self.byte7,
            self.byte8,
            self.byte9,
            self.byte10,
            self.byte11,
            self.byte12,
            self.byte13,
            self.byte14,
            self.byte15,
        ]
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioObjectPropertyAddress {
    pub selector: UInt32,
    pub scope: UInt32,
    pub element: UInt32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioValueRange {
    pub m_minimum: Float64,
    pub m_maximum: Float64,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct AudioStreamBasicDescription {
    pub m_sample_rate: Float64,
    pub m_format_id: UInt32,
    pub m_format_flags: UInt32,
    pub m_bytes_per_packet: UInt32,
    pub m_frames_per_packet: UInt32,
    pub m_bytes_per_frame: UInt32,
    pub m_channels_per_frame: UInt32,
    pub m_bits_per_channel: UInt32,
    pub m_reserved: UInt32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioStreamRangedDescription {
    pub m_format: AudioStreamBasicDescription,
    pub m_sample_rate_range: AudioValueRange,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioChannelDescription {
    pub m_channel_label: UInt32,
    pub m_channel_flags: UInt32,
    pub m_coordinates: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PreferredStereoChannelLayout {
    pub m_channel_layout_tag: UInt32,
    pub m_channel_bitmap: UInt32,
    pub m_number_channel_descriptions: UInt32,
    pub m_channel_descriptions: [AudioChannelDescription; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioBuffer {
    pub m_number_channels: UInt32,
    pub m_data_byte_size: UInt32,
    pub m_data: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioBufferList {
    pub m_number_buffers: UInt32,
    pub m_buffers: [AudioBuffer; 1],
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
        pid_t,
        *const AudioObjectPropertyAddress,
    ) -> Boolean,
    pub is_property_settable: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        pid_t,
        *const AudioObjectPropertyAddress,
        *mut Boolean,
    ) -> OSStatus,
    pub get_property_data_size: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        pid_t,
        *const AudioObjectPropertyAddress,
        UInt32,
        *const c_void,
        *mut UInt32,
    ) -> OSStatus,
    pub get_property_data: unsafe extern "C" fn(
        *mut c_void,
        AudioObjectID,
        pid_t,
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
        pid_t,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum HalObjectKind {
    Plugin,
    InputDevice(usize),
    InputStream(usize),
    OutputDevice(usize),
    OutputStream(usize),
}

const fn slot_to_device_object_id(slot: usize) -> AudioObjectID {
    if slot < SHM_ARENA_INPUT_SLOTS {
        K_VOXID_INPUT_DEVICE_ID_BASE + (slot as AudioObjectID)
    } else {
        K_VOXID_OUTPUT_DEVICE_ID_BASE + ((slot - SHM_ARENA_INPUT_SLOTS) as AudioObjectID)
    }
}

const fn slot_to_stream_object_id(slot: usize) -> AudioObjectID {
    if slot < SHM_ARENA_INPUT_SLOTS {
        K_VOXID_INPUT_STREAM_ID_BASE + (slot as AudioObjectID)
    } else {
        K_VOXID_OUTPUT_STREAM_ID_BASE + ((slot - SHM_ARENA_INPUT_SLOTS) as AudioObjectID)
    }
}

const fn classify_object_id(object_id: AudioObjectID) -> Option<HalObjectKind> {
    if object_id == K_AUDIO_OBJECT_PLUGIN_OBJECT {
        return Some(HalObjectKind::Plugin);
    }
    if object_id >= K_VOXID_INPUT_DEVICE_ID_BASE
        && object_id < K_VOXID_INPUT_DEVICE_ID_BASE + (SHM_ARENA_INPUT_SLOTS as u32)
    {
        return Some(HalObjectKind::InputDevice(
            (object_id - K_VOXID_INPUT_DEVICE_ID_BASE) as usize,
        ));
    }
    if object_id >= K_VOXID_INPUT_STREAM_ID_BASE
        && object_id < K_VOXID_INPUT_STREAM_ID_BASE + (SHM_ARENA_INPUT_SLOTS as u32)
    {
        return Some(HalObjectKind::InputStream(
            (object_id - K_VOXID_INPUT_STREAM_ID_BASE) as usize,
        ));
    }
    if object_id >= K_VOXID_OUTPUT_DEVICE_ID_BASE
        && object_id < K_VOXID_OUTPUT_DEVICE_ID_BASE + (SHM_ARENA_OUTPUT_SLOTS as u32)
    {
        return Some(HalObjectKind::OutputDevice(
            SHM_ARENA_INPUT_SLOTS + ((object_id - K_VOXID_OUTPUT_DEVICE_ID_BASE) as usize),
        ));
    }
    if object_id >= K_VOXID_OUTPUT_STREAM_ID_BASE
        && object_id < K_VOXID_OUTPUT_STREAM_ID_BASE + (SHM_ARENA_OUTPUT_SLOTS as u32)
    {
        return Some(HalObjectKind::OutputStream(
            SHM_ARENA_INPUT_SLOTS + ((object_id - K_VOXID_OUTPUT_STREAM_ID_BASE) as usize),
        ));
    }
    None
}

fn device_uid_for_slot(slot: usize) -> String {
    if slot < SHM_ARENA_INPUT_SLOTS {
        format!("voxid-in-{slot}")
    } else {
        format!("voxid-out-{}", slot - SHM_ARENA_INPUT_SLOTS)
    }
}

fn default_stream_asbd() -> AudioStreamBasicDescription {
    let bytes_per_frame = (CHANNELS as UInt32) * (size_of::<f32>() as UInt32);
    AudioStreamBasicDescription {
        m_sample_rate: f64::from(SAMPLE_RATE_HZ),
        m_format_id: K_AUDIO_FORMAT_LINEAR_PCM,
        m_format_flags: K_AUDIO_FORMAT_FLAG_IS_FLOAT | K_AUDIO_FORMAT_FLAG_IS_PACKED,
        m_bytes_per_packet: bytes_per_frame,
        m_frames_per_packet: 1,
        m_bytes_per_frame: bytes_per_frame,
        m_channels_per_frame: UInt32::from(CHANNELS),
        m_bits_per_channel: 32,
        m_reserved: 0,
    }
}

struct PollOutcome {
    device_list_changed: bool,
    renamed_devices: Vec<AudioObjectID>,
}

/// Old mappings that may wait for audio operations at the same time.
const MAX_RETIRED_ARENAS: usize = 8;
/// Monitor polls for which a detach waits for the last one: 1 s at 50 ms.
const MAX_DETACH_WAIT_TICKS: u8 = 20;
const _: () = assert!(SHM_ARENA_TOTAL_SLOTS == u64::BITS as usize);

/// A mapping that is no longer published, but that an audio operation may still use
/// (docs/adr/0293-wait-for-audio-before-unmapping-shared-memory.md).
struct RetiredArena {
    #[expect(dead_code, reason = "kept only to unmap it on drop")]
    arena: ShmArena,
    /// Slots not yet seen with a count of 0. One bit for each slot.
    waiting: u64,
}

/// Counts one audio operation from before it loads the mapping until it returns.
struct IoInFlight<'a>(&'a AtomicU32);

impl<'a> IoInFlight<'a> {
    fn new(count: &'a AtomicU32) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for IoInFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

struct HalNonRtMetadata {
    shm_name: String,
    display_names: BTreeMap<AudioObjectID, String>,
    shm_arena: Option<ShmArena>,
    attached_via_file: bool,
    slot_present: [bool; SHM_ARENA_TOTAL_SLOTS],
    slot_enabled: [bool; SHM_ARENA_TOTAL_SLOTS],
    observed_generations: [u64; SHM_ARENA_TOTAL_SLOTS],
    last_engine_pid: u32,
    last_peer_alive: bool,
    last_attach_error: Option<String>,
    /// Oldest first.
    retired: Vec<RetiredArena>,
    detach_wait_ticks: u8,
}

impl HalNonRtMetadata {
    fn new() -> Self {
        Self {
            shm_name: SHM_ARENA_NAME.to_string(),
            display_names: BTreeMap::new(),
            shm_arena: None,
            attached_via_file: false,
            slot_present: [false; SHM_ARENA_TOTAL_SLOTS],
            slot_enabled: [false; SHM_ARENA_TOTAL_SLOTS],
            observed_generations: [0; SHM_ARENA_TOTAL_SLOTS],
            last_engine_pid: 0,
            last_peer_alive: false,
            last_attach_error: None,
            retired: Vec::with_capacity(MAX_RETIRED_ARENAS),
            detach_wait_ticks: 0,
        }
    }

    /// Stops publishing the current mapping, and unmaps it once no audio operation can use it.
    fn detach_arena(
        &mut self,
        rt_shm_arena: &AtomicPtr<ShmArenaLayout>,
        io_in_flight: &[AtomicU32; SHM_ARENA_TOTAL_SLOTS],
    ) {
        let Some(arena) = self.shm_arena.take() else {
            return;
        };
        // Clear the pointer before looking at the counts. Audio does the opposite: it counts, then
        // loads. With `SeqCst` on all four, one of the two always sees the other.
        rt_shm_arena.store(core::ptr::null_mut(), Ordering::SeqCst);
        self.attached_via_file = false;
        self.detach_wait_ticks = 0;
        self.retired.push(RetiredArena {
            arena,
            waiting: u64::MAX,
        });
        self.unmap_unused(io_in_flight);
    }

    /// Unmaps the retired mappings for which every slot was seen idle once.
    fn unmap_unused(&mut self, io_in_flight: &[AtomicU32; SHM_ARENA_TOTAL_SLOTS]) {
        if self.retired.is_empty() {
            return;
        }
        let idle = io_in_flight
            .iter()
            .enumerate()
            .filter(|(_, count)| count.load(Ordering::SeqCst) == 0)
            .fold(0_u64, |bits, (slot, _)| bits | (1 << slot));
        for retired in &mut self.retired {
            retired.waiting &= !idle;
        }
        self.retired.retain(|retired| retired.waiting != 0);
    }

    /// Whether a needed detach may go on now. Call it once for each monitor poll.
    fn may_detach(&mut self) -> bool {
        // Older mappings never outlast newer ones, so any entry means that the last one is there.
        if self.retired.is_empty() {
            return true;
        }
        if self.detach_wait_ticks < MAX_DETACH_WAIT_TICKS {
            self.detach_wait_ticks += 1;
            return false;
        }
        if self.retired.len() < MAX_RETIRED_ARENAS {
            return true;
        }
        if self.detach_wait_ticks == MAX_DETACH_WAIT_TICKS {
            self.detach_wait_ticks += 1;
            eprintln!(
                "voxid-hal-driver: {MAX_RETIRED_ARENAS} old shm mappings are still in use; reattach waits"
            );
        }
        false
    }

    fn present_device_ids(&self) -> Vec<AudioObjectID> {
        let mut ids = Vec::new();
        for (idx, &present) in self.slot_present.iter().enumerate() {
            if present {
                ids.push(slot_to_device_object_id(idx));
            }
        }
        ids
    }

    fn is_device_present(&self, slot: usize) -> bool {
        self.slot_present.get(slot).copied().unwrap_or(false)
    }

    fn find_device_by_uid(&self, uid: &str) -> AudioObjectID {
        for (idx, &present) in self.slot_present.iter().enumerate() {
            if present && device_uid_for_slot(idx) == uid {
                return slot_to_device_object_id(idx);
            }
        }
        K_AUDIO_OBJECT_UNKNOWN
    }

    fn poll_shm_updates(&mut self) -> PollOutcome {
        let Some(arena) = &self.shm_arena else {
            return PollOutcome {
                device_list_changed: false,
                renamed_devices: Vec::new(),
            };
        };
        let hdr = arena.header();
        if hdr.magic != SHM_ARENA_MAGIC || hdr.protocol_version != SHM_PROTOCOL_VERSION {
            return PollOutcome {
                device_list_changed: false,
                renamed_devices: Vec::new(),
            };
        }

        let engine_pid = hdr.engine_pid.load(Ordering::Acquire);
        let peer_alive = hdr.peer_alive.load(Ordering::Acquire);
        if !peer_alive {
            let had_devices =
                self.slot_present.iter().any(|&p| p) || !self.display_names.is_empty();
            self.slot_present = [false; SHM_ARENA_TOTAL_SLOTS];
            self.slot_enabled = [false; SHM_ARENA_TOTAL_SLOTS];
            self.display_names.clear();
            self.observed_generations = [0; SHM_ARENA_TOTAL_SLOTS];
            self.last_engine_pid = engine_pid;
            self.last_peer_alive = false;
            return PollOutcome {
                device_list_changed: had_devices,
                renamed_devices: Vec::new(),
            };
        }
        if (self.last_engine_pid != 0 && self.last_engine_pid != engine_pid)
            || (!self.last_peer_alive && peer_alive)
        {
            self.observed_generations = [0; SHM_ARENA_TOTAL_SLOTS];
        }
        self.last_engine_pid = engine_pid;
        self.last_peer_alive = peer_alive;

        let mut device_list_changed = false;
        let mut renamed_devices = Vec::new();

        for (idx, observed) in self.observed_generations.iter_mut().enumerate() {
            let Some(slot) = arena.device_name_slot(idx) else {
                continue;
            };
            if let Some((generation, present, enabled, name)) = slot.read_device_meta()
                && generation != *observed
            {
                *observed = generation;
                let prev_present = self.slot_present[idx];
                self.slot_present[idx] = present;
                self.slot_enabled[idx] = enabled;
                let device_id = slot_to_device_object_id(idx);

                if present {
                    let prev_name = self.display_names.insert(device_id, name.clone());
                    if !prev_present {
                        device_list_changed = true;
                    } else if prev_name.as_deref() != Some(name.as_str()) {
                        renamed_devices.push(device_id);
                    }
                } else {
                    self.display_names.remove(&device_id);
                    if prev_present {
                        device_list_changed = true;
                    }
                }
            }
        }

        PollOutcome {
            device_list_changed,
            renamed_devices,
        }
    }
}

#[repr(C)]
pub struct VoxidHalDriverInstance {
    vtable: *const AudioServerPlugInDriverInterface,
    ref_count: AtomicU32,
    state: HalDriverState,
    host: AtomicPtr<AudioServerPlugInHostInterface>,
    rt_shm_arena: AtomicPtr<ShmArenaLayout>,
    io_running_counts: [AtomicU32; SHM_ARENA_TOTAL_SLOTS],
    device_buffer_frames: [AtomicU32; SHM_ARENA_TOTAL_SLOTS],
    /// Audio operations of each slot that may use the mapping.
    io_in_flight: [AtomicU32; SHM_ARENA_TOTAL_SLOTS],
    non_rt: Mutex<HalNonRtMetadata>,
    stop_monitor: Arc<AtomicBool>,
    monitor_thread: Mutex<Option<JoinHandle<()>>>,
    clock_origin_host_time: u64,
    timebase_numer: u32,
    timebase_denom: u32,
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
    type_uuid: *const c_void,
) -> *mut c_void {
    if type_uuid.is_null() {
        return core::ptr::null_mut();
    }
    let uuid = unsafe { CFUUIDGetUUIDBytes(type_uuid) };
    if uuid.to_bytes() != K_AUDIO_SERVER_PLUGIN_TYPE_UUID {
        return core::ptr::null_mut();
    }
    let mut tb = MachTimebaseInfoData { numer: 1, denom: 1 };
    unsafe {
        let _ = mach_timebase_info(&mut tb);
    }
    if tb.denom == 0 {
        tb.numer = 1;
        tb.denom = 1;
    }
    let origin = unsafe { mach_absolute_time() };
    let instance = Box::new(VoxidHalDriverInstance {
        vtable: &VTABLE,
        ref_count: AtomicU32::new(1),
        state: HalDriverState::new(),
        host: AtomicPtr::new(core::ptr::null_mut()),
        rt_shm_arena: AtomicPtr::new(core::ptr::null_mut()),
        io_running_counts: core::array::from_fn(|_| AtomicU32::new(0)),
        device_buffer_frames: core::array::from_fn(|_| AtomicU32::new(DEFAULT_BUFFER_FRAMES)),
        io_in_flight: core::array::from_fn(|_| AtomicU32::new(0)),
        non_rt: Mutex::new(HalNonRtMetadata::new()),
        stop_monitor: Arc::new(AtomicBool::new(false)),
        monitor_thread: Mutex::new(None),
        clock_origin_host_time: origin,
        timebase_numer: tb.numer,
        timebase_denom: tb.denom,
    });
    Box::into_raw(instance).cast::<c_void>()
}

unsafe extern "C" fn query_interface(
    this: *mut c_void,
    iid: CFUUIDBytes,
    out: *mut *mut c_void,
) -> HRESULT {
    if this.is_null() || out.is_null() {
        return E_NOINTERFACE;
    }
    let iid_bytes = iid.to_bytes();
    if iid_bytes != I_UNKNOWN_UUID && iid_bytes != K_AUDIO_SERVER_PLUGIN_DRIVER_INTERFACE_UUID {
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
        inst.rt_shm_arena
            .store(core::ptr::null_mut(), Ordering::Release);
        drop(unsafe { Box::from_raw(this.cast::<VoxidHalDriverInstance>()) });
        return 0;
    }
    prev - 1
}

fn scope_matches(requested: UInt32, expected: UInt32) -> bool {
    requested == expected || requested == K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD
}

fn scope_is_global_or_wildcard(scope: UInt32) -> bool {
    scope == K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL || scope == K_AUDIO_OBJECT_PROPERTY_SCOPE_WILDCARD
}

fn is_name_property(address: &AudioObjectPropertyAddress) -> bool {
    let selector_ok = address.selector == K_AUDIO_OBJECT_PROPERTY_NAME
        || address.selector == K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CF_STRING;
    selector_ok
        && scope_is_global_or_wildcard(address.scope)
        && address.element == K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN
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

fn notify_device_list_changed(host: *mut AudioServerPlugInHostInterface) {
    if host.is_null() {
        return;
    }
    let addresses = [
        AudioObjectPropertyAddress {
            selector: K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        },
        AudioObjectPropertyAddress {
            selector: K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        },
    ];
    // SAFETY: `host` was provided by CoreAudio in `initialize` and checked non-null.
    if let Some(cb) = unsafe { (*host).properties_changed } {
        unsafe {
            let _ = cb(
                host,
                K_AUDIO_OBJECT_PLUGIN_OBJECT,
                addresses.len() as UInt32,
                addresses.as_ptr(),
            );
        }
    }
}

fn notify_property_selector_changed(
    host: *mut AudioServerPlugInHostInterface,
    object_id: AudioObjectID,
    selector: UInt32,
) {
    if host.is_null() {
        return;
    }
    let address = AudioObjectPropertyAddress {
        selector,
        scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    // SAFETY: `host` was provided by CoreAudio in `initialize` and checked non-null.
    if let Some(cb) = unsafe { (*host).properties_changed } {
        unsafe {
            let _ = cb(host, object_id, 1, &address);
        }
    }
}

fn emit_poll_notifications(host: *mut AudioServerPlugInHostInterface, outcome: &PollOutcome) {
    if outcome.device_list_changed {
        notify_device_list_changed(host);
    }
    for &object_id in &outcome.renamed_devices {
        notify_properties_changed(host, object_id);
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
) -> Result<(), voxid_shm::AudioBackendError> {
    if this.is_null() {
        return Err(voxid_shm::AudioBackendError::BackendUnavailable(
            "null driver instance".to_string(),
        ));
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let arena = ShmArena::open_existing(shm_name)?;
    let layout_ptr = arena.as_layout_ptr().cast_mut();
    let outcome = {
        let mut guard = inst.non_rt.lock().map_err(|_| {
            voxid_shm::AudioBackendError::IpcError("non_rt lock poisoned".to_string())
        })?;
        guard.unmap_unused(&inst.io_in_flight);
        if guard.shm_arena.is_some() && guard.retired.len() >= MAX_RETIRED_ARENAS {
            return Err(voxid_shm::AudioBackendError::IpcError(
                "too many old shm mappings are still in use".to_string(),
            ));
        }
        guard.detach_arena(&inst.rt_shm_arena, &inst.io_in_flight);
        guard.shm_name = shm_name.to_string();
        guard.shm_arena = Some(arena);
        guard.observed_generations = [0; SHM_ARENA_TOTAL_SLOTS];
        inst.rt_shm_arena.store(layout_ptr, Ordering::SeqCst);
        guard.poll_shm_updates()
    };
    let host = inst.host.load(Ordering::Acquire);
    emit_poll_notifications(host, &outcome);
    Ok(())
}

/// Sets the shared-memory name monitored by the background thread when unattached.
///
/// # Safety
///
/// `this` must be a valid pointer returned by [`voxid_hal_plugin_factory`].
pub unsafe fn set_monitored_shm_name(this: *mut c_void, shm_name: &str) {
    if this.is_null() {
        return;
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    if let Ok(mut guard) = inst.non_rt.lock() {
        guard.shm_name = shm_name.to_string();
    }
}

fn try_open_shm_arena(shm_name: &str) -> Result<(ShmArena, bool), String> {
    if shm_name == SHM_ARENA_NAME {
        match ShmArena::open_existing(shm_name) {
            Ok(arena) => Ok((arena, false)),
            Err(shm_err) => ShmArena::open_existing_file(SHM_FILE_FALLBACK_PATH)
                .map(|arena| (arena, true))
                .map_err(|file_err| format!("shm_open={shm_err}; file_fallback={file_err}")),
        }
    } else {
        ShmArena::open_existing(shm_name)
            .map(|arena| (arena, false))
            .map_err(|shm_err| format!("shm_open={shm_err}"))
    }
}

/// Polls the attached SHM arena once from a non-realtime context and emits `PropertiesChanged`.
/// If not yet attached, attempts `ShmArena::open_existing` on the configured SHM name.
///
/// # Safety
///
/// `this` must be a valid pointer returned by [`voxid_hal_plugin_factory`].
pub unsafe fn poll_shm_names_once(this: *mut c_void) -> Vec<AudioObjectID> {
    unsafe { poll_shm_names_inner(this, true) }
}

unsafe fn poll_shm_names_inner(this: *mut c_void, emit_notifications: bool) -> Vec<AudioObjectID> {
    if this.is_null() {
        return Vec::new();
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let outcome = match inst.non_rt.lock() {
        Ok(mut guard) => {
            guard.unmap_unused(&inst.io_in_flight);
            let mut outcome = guard.poll_shm_updates();
            let should_reopen = if let Some(ref arena) = guard.shm_arena {
                let hdr = arena.header();
                let invalid_header =
                    hdr.magic != SHM_ARENA_MAGIC || hdr.protocol_version != SHM_PROTOCOL_VERSION;
                let peer_dead = !hdr.peer_alive.load(Ordering::Acquire);
                let pid_changed = guard.last_engine_pid != 0
                    && hdr.engine_pid.load(Ordering::Acquire) != guard.last_engine_pid;
                let path_switched = guard.shm_name == SHM_ARENA_NAME
                    && guard.attached_via_file
                    && !std::path::Path::new(SHM_FILE_FALLBACK_PATH).exists();
                invalid_header || peer_dead || pid_changed || path_switched
            } else {
                false
            };

            if !should_reopen {
                guard.detach_wait_ticks = 0;
            } else if guard.may_detach() {
                guard.detach_arena(&inst.rt_shm_arena, &inst.io_in_flight);
            }

            if guard.shm_arena.is_none() {
                match try_open_shm_arena(&guard.shm_name) {
                    Ok((arena, via_file)) => {
                        let hdr = arena.header();
                        if hdr.magic == SHM_ARENA_MAGIC
                            && hdr.protocol_version == SHM_PROTOCOL_VERSION
                        {
                            let layout_ptr = arena.as_layout_ptr().cast_mut();
                            guard.shm_arena = Some(arena);
                            guard.attached_via_file = via_file;
                            guard.observed_generations = [0; SHM_ARENA_TOTAL_SLOTS];
                            guard.last_attach_error = None;
                            inst.rt_shm_arena.store(layout_ptr, Ordering::SeqCst);
                            let next_outcome = guard.poll_shm_updates();
                            outcome.device_list_changed |= next_outcome.device_list_changed;
                            outcome.renamed_devices.extend(next_outcome.renamed_devices);
                        }
                    }
                    Err(err_msg) => {
                        if guard.last_attach_error.as_deref() != Some(err_msg.as_str()) {
                            eprintln!("voxid-hal-driver: shm attach failed: {err_msg}");
                            guard.last_attach_error = Some(err_msg);
                        }
                    }
                }
            }
            outcome
        }
        Err(_) => PollOutcome {
            device_list_changed: false,
            renamed_devices: Vec::new(),
        },
    };
    let host = inst.host.load(Ordering::Acquire);
    if emit_notifications {
        emit_poll_notifications(host, &outcome);
    }
    let mut changed = outcome.renamed_devices;
    if outcome.device_list_changed {
        changed.push(K_AUDIO_OBJECT_PLUGIN_OBJECT);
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

/// One 50 ms step of the monitor thread. Without a mapping, it looks for one every 0.5 s.
///
/// # Safety
///
/// `this` must be a valid pointer returned by [`voxid_hal_plugin_factory`].
unsafe fn monitor_tick(this: *mut c_void, unattached_ticks: &mut u8) {
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let attached = !inst.rt_shm_arena.load(Ordering::Acquire).is_null();
    if attached || *unattached_ticks == 0 {
        let _ = unsafe { poll_shm_names_once(this) };
    } else if let Ok(mut guard) = inst.non_rt.lock() {
        guard.unmap_unused(&inst.io_in_flight);
    }
    *unattached_ticks = if attached {
        0
    } else {
        (*unattached_ticks + 1) % 10
    };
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
    let _ = unsafe { poll_shm_names_inner(this, false) };

    if let Ok(mut guard) = inst.monitor_thread.lock()
        && guard.is_none()
        && !host.is_null()
    {
        let inst_addr = this as usize;
        let stop = Arc::clone(&inst.stop_monitor);
        if let Ok(handle) = std::thread::Builder::new()
            .name("voxid-hal-name-monitor".to_string())
            .spawn(move || {
                let mut unattached_ticks: u8 = 0;
                while !stop.load(Ordering::Acquire) {
                    unsafe { monitor_tick(inst_addr as *mut c_void, &mut unattached_ticks) };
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
    K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR
}

unsafe extern "C" fn destroy_device(_this: *mut c_void, _device_id: AudioObjectID) -> OSStatus {
    K_AUDIO_HARDWARE_UNSUPPORTED_OPERATION_ERROR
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

fn cf_string_from_str(s: &str) -> Option<*const c_void> {
    let bytes = s.as_bytes();
    let cf_str = unsafe {
        CFStringCreateWithBytes(
            core::ptr::null(),
            bytes.as_ptr(),
            bytes.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
            0,
        )
    };
    if cf_str.is_null() { None } else { Some(cf_str) }
}

fn copy_device_icon_url() -> Option<*const c_void> {
    let bundle_id = cf_string_from_str(DRIVER_BUNDLE_ID)?;
    let bundle = unsafe { CFBundleGetBundleWithIdentifier(bundle_id) };
    unsafe { CFRelease(bundle_id) };
    if bundle.is_null() {
        return None;
    }
    let name = cf_string_from_str("Voxid")?;
    let Some(ext) = cf_string_from_str("icns") else {
        unsafe { CFRelease(name) };
        return None;
    };
    let url = unsafe { CFBundleCopyResourceURL(bundle, name, ext, core::ptr::null()) };
    unsafe {
        CFRelease(name);
        CFRelease(ext);
    }
    if url.is_null() { None } else { Some(url) }
}

fn write_cf_string(
    s: &str,
    in_data_size: UInt32,
    out_data_size: *mut UInt32,
    out_data: *mut c_void,
) -> OSStatus {
    let required = size_of::<*const c_void>() as UInt32;
    if out_data.is_null() || in_data_size < required {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
    }
    let Some(cf_str) = cf_string_from_str(s) else {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    };
    unsafe {
        *out_data.cast::<*const c_void>() = cf_str;
        *out_data_size = required;
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

fn write_u32(
    val: UInt32,
    in_data_size: UInt32,
    out_data_size: *mut UInt32,
    out_data: *mut c_void,
) -> OSStatus {
    let required = size_of::<UInt32>() as UInt32;
    if out_data.is_null() || in_data_size < required {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
    }
    unsafe {
        *out_data.cast::<UInt32>() = val;
        *out_data_size = required;
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

fn write_f64(
    val: Float64,
    in_data_size: UInt32,
    out_data_size: *mut UInt32,
    out_data: *mut c_void,
) -> OSStatus {
    let required = size_of::<Float64>() as UInt32;
    if out_data.is_null() || in_data_size < required {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
    }
    unsafe {
        *out_data.cast::<Float64>() = val;
        *out_data_size = required;
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

fn write_pod<T: Copy>(
    val: T,
    in_data_size: UInt32,
    out_data_size: *mut UInt32,
    out_data: *mut c_void,
) -> OSStatus {
    let required = size_of::<T>() as UInt32;
    if out_data.is_null() || in_data_size < required {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
    }
    unsafe {
        out_data.cast::<T>().write_unaligned(val);
        *out_data_size = required;
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

fn write_object_id_list(
    ids: &[AudioObjectID],
    in_data_size: UInt32,
    out_data_size: *mut UInt32,
    out_data: *mut c_void,
) -> OSStatus {
    let total_bytes = core::mem::size_of_val(ids) as UInt32;
    if total_bytes == 0 {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_NO_ERROR;
    }
    if out_data.is_null() {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
    }
    let count = (in_data_size as usize / size_of::<AudioObjectID>()).min(ids.len());
    let written = (count * size_of::<AudioObjectID>()) as UInt32;
    unsafe {
        core::ptr::copy_nonoverlapping(ids.as_ptr(), out_data.cast::<AudioObjectID>(), count);
        *out_data_size = written;
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

fn device_stream_direction_scope(slot: usize) -> UInt32 {
    if slot < SHM_ARENA_INPUT_SLOTS {
        // voxid Virtual Input receives audio from external apps (CoreAudio Output)
        K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT
    } else {
        // voxid Virtual Output supplies audio to external apps (CoreAudio Input)
        K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT
    }
}

fn write_zeroed_bytes(
    byte_len: usize,
    in_data_size: UInt32,
    out_data_size: *mut UInt32,
    out_data: *mut c_void,
) -> OSStatus {
    let required = byte_len as UInt32;
    if out_data.is_null() || in_data_size < required {
        unsafe {
            *out_data_size = 0;
        }
        return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
    }
    unsafe {
        core::ptr::write_bytes(out_data.cast::<u8>(), 0, byte_len);
        *out_data_size = required;
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

fn element_is_main_or_wildcard(element: UInt32) -> bool {
    element == K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN
        || element == K_AUDIO_OBJECT_PROPERTY_ELEMENT_WILDCARD
}

fn device_has_stream_in_scope(slot: usize, scope: UInt32) -> bool {
    scope_is_global_or_wildcard(scope) || scope == device_stream_direction_scope(slot)
}

fn scope_is_io_or_wildcard(scope: UInt32) -> bool {
    scope_matches(scope, K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT)
        || scope_matches(scope, K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT)
}

fn device_has_property(selector: UInt32, scope: UInt32) -> bool {
    match selector {
        K_AUDIO_OBJECT_PROPERTY_BASE_CLASS
        | K_AUDIO_OBJECT_PROPERTY_CLASS
        | K_AUDIO_OBJECT_PROPERTY_OWNER
        | K_AUDIO_OBJECT_PROPERTY_CONTROL_LIST
        | K_AUDIO_OBJECT_PROPERTY_NAME
        | K_AUDIO_DEVICE_PROPERTY_DEVICE_UID
        | K_AUDIO_DEVICE_PROPERTY_MODEL_UID
        | K_AUDIO_DEVICE_PROPERTY_MANUFACTURER
        | K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE
        | K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE
        | K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING
        | K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE
        | K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES
        | K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE
        | K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE
        | K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD
        | K_AUDIO_DEVICE_PROPERTY_CLOCK_DOMAIN
        | K_AUDIO_DEVICE_PROPERTY_RELATED_DEVICES => scope_is_global_or_wildcard(scope),
        K_AUDIO_DEVICE_PROPERTY_ICON => {
            scope_is_global_or_wildcard(scope)
                && copy_device_icon_url().is_some_and(|url| {
                    unsafe { CFRelease(url) };
                    true
                })
        }
        K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_DEVICE
        | K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_SYSTEM_DEVICE
        | K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET
        | K_AUDIO_DEVICE_PROPERTY_LATENCY
        | K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO
        | K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT => scope_is_io_or_wildcard(scope),
        K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS
        | K_AUDIO_DEVICE_PROPERTY_STREAMS
        | K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION
        | K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN => {
            scope_is_global_or_wildcard(scope) || scope_is_io_or_wildcard(scope)
        }
        _ => false,
    }
}

unsafe extern "C" fn has_property(
    this: *mut c_void,
    object_id: AudioObjectID,
    _client_process_id: pid_t,
    address: *const AudioObjectPropertyAddress,
) -> Boolean {
    if address.is_null() {
        return 0;
    }
    let addr = unsafe { &*address };
    if !element_is_main_or_wildcard(addr.element) {
        return 0;
    }
    match classify_object_id(object_id) {
        Some(HalObjectKind::Plugin) => {
            if !scope_is_global_or_wildcard(addr.scope) {
                return 0;
            }
            u8::from(matches!(
                addr.selector,
                K_AUDIO_OBJECT_PROPERTY_BASE_CLASS
                    | K_AUDIO_OBJECT_PROPERTY_CLASS
                    | K_AUDIO_OBJECT_PROPERTY_OWNER
                    | K_AUDIO_OBJECT_PROPERTY_NAME
                    | K_AUDIO_OBJECT_PROPERTY_MANUFACTURER
                    | K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST
                    | K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS
                    | K_AUDIO_PLUGIN_PROPERTY_TRANSLATE_UID_TO_DEVICE
                    | K_AUDIO_PLUGIN_PROPERTY_RESOURCE_BUNDLE
                    | K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID
            ))
        }
        Some(HalObjectKind::InputDevice(slot) | HalObjectKind::OutputDevice(slot)) => {
            if this.is_null() {
                return 0;
            }
            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
            let present = inst.non_rt.lock().is_ok_and(|g| g.is_device_present(slot));
            if !present {
                return 0;
            }
            u8::from(device_has_property(addr.selector, addr.scope))
        }
        Some(HalObjectKind::InputStream(slot) | HalObjectKind::OutputStream(slot)) => {
            if this.is_null() || !scope_is_global_or_wildcard(addr.scope) {
                return 0;
            }
            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
            let present = inst.non_rt.lock().is_ok_and(|g| g.is_device_present(slot));
            if !present {
                return 0;
            }
            u8::from(matches!(
                addr.selector,
                K_AUDIO_OBJECT_PROPERTY_BASE_CLASS
                    | K_AUDIO_OBJECT_PROPERTY_CLASS
                    | K_AUDIO_OBJECT_PROPERTY_OWNER
                    | K_AUDIO_STREAM_PROPERTY_IS_ACTIVE
                    | K_AUDIO_STREAM_PROPERTY_DIRECTION
                    | K_AUDIO_STREAM_PROPERTY_TERMINAL_TYPE
                    | K_AUDIO_STREAM_PROPERTY_STARTING_CHANNEL
                    | K_AUDIO_STREAM_PROPERTY_LATENCY
                    | K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT
                    | K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT
                    | K_AUDIO_STREAM_PROPERTY_AVAILABLE_VIRTUAL_FORMATS
                    | K_AUDIO_STREAM_PROPERTY_AVAILABLE_PHYSICAL_FORMATS
            ))
        }
        None => {
            // Backward compatibility for direct `set_object_display_name` test IDs.
            if is_name_property(addr) && !this.is_null() {
                let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
                if let Ok(guard) = inst.non_rt.lock()
                    && guard.display_names.contains_key(&object_id)
                {
                    return 1;
                }
            }
            0
        }
    }
}

unsafe fn qualifier_allows_classes(
    qualifier_data_size: UInt32,
    qualifier_data: *const c_void,
    allowed: &[UInt32],
) -> bool {
    let count = (qualifier_data_size as usize) / size_of::<UInt32>();
    if qualifier_data.is_null() || count == 0 {
        return true;
    }
    let ptr = qualifier_data.cast::<UInt32>();
    for i in 0..count {
        let class_id = unsafe { ptr.add(i).read_unaligned() };
        if allowed.contains(&class_id) {
            return true;
        }
    }
    false
}

unsafe fn object_exists(
    this: *mut c_void,
    object_id: AudioObjectID,
    addr: &AudioObjectPropertyAddress,
) -> bool {
    if this.is_null() {
        return false;
    }
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    match classify_object_id(object_id) {
        Some(HalObjectKind::Plugin) => true,
        Some(
            HalObjectKind::InputDevice(slot)
            | HalObjectKind::OutputDevice(slot)
            | HalObjectKind::InputStream(slot)
            | HalObjectKind::OutputStream(slot),
        ) => inst.non_rt.lock().is_ok_and(|g| g.is_device_present(slot)),
        None => {
            is_name_property(addr)
                && inst
                    .non_rt
                    .lock()
                    .is_ok_and(|g| g.display_names.contains_key(&object_id))
        }
    }
}

unsafe extern "C" fn is_property_settable(
    this: *mut c_void,
    object_id: AudioObjectID,
    client_process_id: pid_t,
    address: *const AudioObjectPropertyAddress,
    out_is_settable: *mut Boolean,
) -> OSStatus {
    if address.is_null() {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let addr = unsafe { &*address };
    if !unsafe { object_exists(this, object_id, addr) } {
        return K_AUDIO_HARDWARE_BAD_OBJECT_ERROR;
    }
    if unsafe { has_property(this, object_id, client_process_id, address) } == 0 {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let settable = matches!(
        (classify_object_id(object_id), addr.selector),
        (
            Some(HalObjectKind::InputDevice(_) | HalObjectKind::OutputDevice(_)),
            K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE | K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE
        ) | (
            Some(HalObjectKind::InputStream(_) | HalObjectKind::OutputStream(_)),
            K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT | K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT
        )
    );
    if !out_is_settable.is_null() {
        unsafe {
            *out_is_settable = u8::from(settable);
        }
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn get_property_data_size(
    this: *mut c_void,
    object_id: AudioObjectID,
    _client_process_id: pid_t,
    address: *const AudioObjectPropertyAddress,
    qualifier_data_size: UInt32,
    qualifier_data: *const c_void,
    out_data_size: *mut UInt32,
) -> OSStatus {
    if address.is_null() || out_data_size.is_null() {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let addr = unsafe { &*address };
    if !unsafe { object_exists(this, object_id, addr) } {
        unsafe { *out_data_size = 0 };
        return K_AUDIO_HARDWARE_BAD_OBJECT_ERROR;
    }
    if !element_is_main_or_wildcard(addr.element) {
        unsafe { *out_data_size = 0 };
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }

    match classify_object_id(object_id) {
        Some(HalObjectKind::Plugin) => {
            if !scope_is_global_or_wildcard(addr.scope) {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            match addr.selector {
                K_AUDIO_OBJECT_PROPERTY_BASE_CLASS
                | K_AUDIO_OBJECT_PROPERTY_CLASS
                | K_AUDIO_OBJECT_PROPERTY_OWNER
                | K_AUDIO_PLUGIN_PROPERTY_TRANSLATE_UID_TO_DEVICE => {
                    unsafe { *out_data_size = size_of::<UInt32>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_OBJECT_PROPERTY_NAME
                | K_AUDIO_OBJECT_PROPERTY_MANUFACTURER
                | K_AUDIO_PLUGIN_PROPERTY_RESOURCE_BUNDLE
                | K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID => {
                    unsafe { *out_data_size = size_of::<*const c_void>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST => {
                    let count = if this.is_null() {
                        0
                    } else {
                        let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
                        inst.non_rt
                            .lock()
                            .map_or(0, |g| g.present_device_ids().len())
                    };
                    unsafe { *out_data_size = (count * size_of::<AudioObjectID>()) as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => {
                    let allowed = unsafe {
                        qualifier_allows_classes(
                            qualifier_data_size,
                            qualifier_data,
                            &[K_AUDIO_OBJECT_CLASS_ID, K_AUDIO_DEVICE_CLASS_ID],
                        )
                    };
                    let count = if !allowed || this.is_null() {
                        0
                    } else {
                        let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
                        inst.non_rt
                            .lock()
                            .map_or(0, |g| g.present_device_ids().len())
                    };
                    unsafe { *out_data_size = (count * size_of::<AudioObjectID>()) as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                _ => {
                    unsafe { *out_data_size = 0 };
                    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                }
            }
        }
        Some(HalObjectKind::InputDevice(slot) | HalObjectKind::OutputDevice(slot)) => {
            if this.is_null() {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
            let present = inst.non_rt.lock().is_ok_and(|g| g.is_device_present(slot));
            if !present || !device_has_property(addr.selector, addr.scope) {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            match addr.selector {
                K_AUDIO_OBJECT_PROPERTY_BASE_CLASS
                | K_AUDIO_OBJECT_PROPERTY_CLASS
                | K_AUDIO_OBJECT_PROPERTY_OWNER
                | K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_DEVICE
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_SYSTEM_DEVICE
                | K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET
                | K_AUDIO_DEVICE_PROPERTY_LATENCY
                | K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE
                | K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD
                | K_AUDIO_DEVICE_PROPERTY_CLOCK_DOMAIN
                | K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN
                | K_AUDIO_DEVICE_PROPERTY_RELATED_DEVICES => {
                    unsafe { *out_data_size = size_of::<UInt32>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO => {
                    unsafe { *out_data_size = (2 * size_of::<UInt32>()) as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT => {
                    unsafe {
                        *out_data_size = size_of::<PreferredStereoChannelLayout>() as UInt32;
                    }
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_OBJECT_PROPERTY_NAME
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_UID
                | K_AUDIO_DEVICE_PROPERTY_MODEL_UID
                | K_AUDIO_DEVICE_PROPERTY_MANUFACTURER
                | K_AUDIO_DEVICE_PROPERTY_ICON => {
                    unsafe { *out_data_size = size_of::<*const c_void>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_OBJECT_PROPERTY_CONTROL_LIST => {
                    unsafe { *out_data_size = 0 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => {
                    let allowed = unsafe {
                        qualifier_allows_classes(
                            qualifier_data_size,
                            qualifier_data,
                            &[K_AUDIO_OBJECT_CLASS_ID, K_AUDIO_STREAM_CLASS_ID],
                        )
                    };
                    let count =
                        usize::from(allowed && device_has_stream_in_scope(slot, addr.scope));
                    unsafe { *out_data_size = (count * size_of::<AudioObjectID>()) as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_DEVICE_PROPERTY_STREAMS => {
                    let count = usize::from(device_has_stream_in_scope(slot, addr.scope));
                    unsafe { *out_data_size = (count * size_of::<AudioObjectID>()) as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION => {
                    let bytes = if device_has_stream_in_scope(slot, addr.scope) {
                        size_of::<AudioBufferList>() as UInt32
                    } else {
                        offset_of!(AudioBufferList, m_buffers) as UInt32
                    };
                    unsafe { *out_data_size = bytes };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE => {
                    unsafe { *out_data_size = size_of::<Float64>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES
                | K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE => {
                    unsafe { *out_data_size = size_of::<AudioValueRange>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                _ => {
                    unsafe { *out_data_size = 0 };
                    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                }
            }
        }
        Some(HalObjectKind::InputStream(slot) | HalObjectKind::OutputStream(slot)) => {
            if this.is_null() || !scope_is_global_or_wildcard(addr.scope) {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
            let present = inst.non_rt.lock().is_ok_and(|g| g.is_device_present(slot));
            if !present {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            match addr.selector {
                K_AUDIO_OBJECT_PROPERTY_BASE_CLASS
                | K_AUDIO_OBJECT_PROPERTY_CLASS
                | K_AUDIO_OBJECT_PROPERTY_OWNER
                | K_AUDIO_STREAM_PROPERTY_IS_ACTIVE
                | K_AUDIO_STREAM_PROPERTY_DIRECTION
                | K_AUDIO_STREAM_PROPERTY_TERMINAL_TYPE
                | K_AUDIO_STREAM_PROPERTY_STARTING_CHANNEL
                | K_AUDIO_STREAM_PROPERTY_LATENCY => {
                    unsafe { *out_data_size = size_of::<UInt32>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT
                | K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT => {
                    unsafe { *out_data_size = size_of::<AudioStreamBasicDescription>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                K_AUDIO_STREAM_PROPERTY_AVAILABLE_VIRTUAL_FORMATS
                | K_AUDIO_STREAM_PROPERTY_AVAILABLE_PHYSICAL_FORMATS => {
                    unsafe { *out_data_size = size_of::<AudioStreamRangedDescription>() as UInt32 };
                    K_AUDIO_HARDWARE_NO_ERROR
                }
                _ => {
                    unsafe { *out_data_size = 0 };
                    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                }
            }
        }
        None => {
            if is_name_property(addr)
                && !this.is_null()
                && unsafe { &*(this.cast::<VoxidHalDriverInstance>()) }
                    .non_rt
                    .lock()
                    .is_ok_and(|g| g.display_names.contains_key(&object_id))
            {
                unsafe { *out_data_size = size_of::<*const c_void>() as UInt32 };
                return K_AUDIO_HARDWARE_NO_ERROR;
            }
            unsafe { *out_data_size = 0 };
            K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
        }
    }
}

unsafe extern "C" fn get_property_data(
    this: *mut c_void,
    object_id: AudioObjectID,
    _client_process_id: pid_t,
    address: *const AudioObjectPropertyAddress,
    qualifier_data_size: UInt32,
    qualifier_data: *const c_void,
    in_data_size: UInt32,
    out_data_size: *mut UInt32,
    out_data: *mut c_void,
) -> OSStatus {
    if address.is_null() || out_data_size.is_null() {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let addr = unsafe { &*address };
    if !unsafe { object_exists(this, object_id, addr) } {
        unsafe { *out_data_size = 0 };
        return K_AUDIO_HARDWARE_BAD_OBJECT_ERROR;
    }
    if !element_is_main_or_wildcard(addr.element) {
        unsafe { *out_data_size = 0 };
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }

    match classify_object_id(object_id) {
        Some(HalObjectKind::Plugin) => {
            if !scope_is_global_or_wildcard(addr.scope) {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            match addr.selector {
                K_AUDIO_OBJECT_PROPERTY_BASE_CLASS => write_u32(
                    K_AUDIO_OBJECT_CLASS_ID,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_OBJECT_PROPERTY_CLASS => write_u32(
                    K_AUDIO_PLUGIN_CLASS_ID,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_OBJECT_PROPERTY_OWNER => write_u32(
                    K_AUDIO_OBJECT_UNKNOWN,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_OBJECT_PROPERTY_NAME => {
                    write_cf_string("Voxid", in_data_size, out_data_size, out_data)
                }
                K_AUDIO_OBJECT_PROPERTY_MANUFACTURER => {
                    write_cf_string("voxid", in_data_size, out_data_size, out_data)
                }
                K_AUDIO_PLUGIN_PROPERTY_RESOURCE_BUNDLE => {
                    write_cf_string("", in_data_size, out_data_size, out_data)
                }
                K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID => {
                    write_cf_string(DRIVER_BUNDLE_ID, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_PLUGIN_PROPERTY_DEVICE_LIST => {
                    let ids = if this.is_null() {
                        Vec::new()
                    } else {
                        let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
                        inst.non_rt
                            .lock()
                            .map(|g| g.present_device_ids())
                            .unwrap_or_default()
                    };
                    write_object_id_list(&ids, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => {
                    let allowed = unsafe {
                        qualifier_allows_classes(
                            qualifier_data_size,
                            qualifier_data,
                            &[K_AUDIO_OBJECT_CLASS_ID, K_AUDIO_DEVICE_CLASS_ID],
                        )
                    };
                    let ids = if !allowed || this.is_null() {
                        Vec::new()
                    } else {
                        let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
                        inst.non_rt
                            .lock()
                            .map(|g| g.present_device_ids())
                            .unwrap_or_default()
                    };
                    write_object_id_list(&ids, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_PLUGIN_PROPERTY_TRANSLATE_UID_TO_DEVICE => {
                    let mut matched = K_AUDIO_OBJECT_UNKNOWN;
                    if !this.is_null()
                        && let Some(cf_uid) = unsafe {
                            read_qualifier_cfstring_ptr(qualifier_data_size, qualifier_data)
                        }
                        && !cf_uid.is_null()
                    {
                        let mut buf = [0_i8; 128];
                        if unsafe {
                            CFStringGetCString(
                                cf_uid,
                                buf.as_mut_ptr(),
                                128,
                                K_CF_STRING_ENCODING_UTF8,
                            )
                        } != 0
                            && let Ok(uid_str) =
                                unsafe { core::ffi::CStr::from_ptr(buf.as_ptr()) }.to_str()
                        {
                            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
                            if let Ok(guard) = inst.non_rt.lock() {
                                matched = guard.find_device_by_uid(uid_str);
                            }
                        }
                    }
                    write_u32(matched, in_data_size, out_data_size, out_data)
                }
                _ => {
                    unsafe { *out_data_size = 0 };
                    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                }
            }
        }
        Some(HalObjectKind::InputDevice(slot) | HalObjectKind::OutputDevice(slot)) => {
            if this.is_null() {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
            let (present, name) = match inst.non_rt.lock() {
                Ok(g) => (
                    g.is_device_present(slot),
                    g.display_names.get(&object_id).cloned(),
                ),
                Err(_) => (false, None),
            };
            if !present || !device_has_property(addr.selector, addr.scope) {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            let stream_id = slot_to_stream_object_id(slot);
            match addr.selector {
                K_AUDIO_OBJECT_PROPERTY_BASE_CLASS => write_u32(
                    K_AUDIO_OBJECT_CLASS_ID,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_OBJECT_PROPERTY_CLASS => write_u32(
                    K_AUDIO_DEVICE_CLASS_ID,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_OBJECT_PROPERTY_OWNER => write_u32(
                    K_AUDIO_OBJECT_PLUGIN_OBJECT,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_OBJECT_PROPERTY_CONTROL_LIST => {
                    write_object_id_list(&[], in_data_size, out_data_size, out_data)
                }
                K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS => {
                    let allowed = unsafe {
                        qualifier_allows_classes(
                            qualifier_data_size,
                            qualifier_data,
                            &[K_AUDIO_OBJECT_CLASS_ID, K_AUDIO_STREAM_CLASS_ID],
                        )
                    };
                    if allowed && device_has_stream_in_scope(slot, addr.scope) {
                        write_object_id_list(&[stream_id], in_data_size, out_data_size, out_data)
                    } else {
                        write_object_id_list(&[], in_data_size, out_data_size, out_data)
                    }
                }
                K_AUDIO_OBJECT_PROPERTY_NAME => {
                    let display = name.unwrap_or_else(|| device_uid_for_slot(slot));
                    write_cf_string(&display, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_DEVICE_UID => write_cf_string(
                    &device_uid_for_slot(slot),
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_DEVICE_PROPERTY_MODEL_UID => write_cf_string(
                    "com.github.tett23.voxid.virtual-device",
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_DEVICE_PROPERTY_MANUFACTURER => {
                    write_cf_string("voxid", in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE => write_u32(
                    K_AUDIO_DEVICE_TRANSPORT_TYPE_VIRTUAL,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_ALIVE => {
                    write_u32(1, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING => {
                    let running =
                        u32::from(inst.io_running_counts[slot].load(Ordering::Acquire) > 0);
                    write_u32(running, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_DEVICE
                | K_AUDIO_DEVICE_PROPERTY_DEVICE_CAN_BE_DEFAULT_SYSTEM_DEVICE => {
                    let can_default = u32::from(device_has_stream_in_scope(slot, addr.scope));
                    write_u32(can_default, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_STREAMS => {
                    if device_has_stream_in_scope(slot, addr.scope) {
                        write_object_id_list(&[stream_id], in_data_size, out_data_size, out_data)
                    } else {
                        write_object_id_list(&[], in_data_size, out_data_size, out_data)
                    }
                }
                K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION => {
                    if device_has_stream_in_scope(slot, addr.scope) {
                        let list = AudioBufferList {
                            m_number_buffers: 1,
                            m_buffers: [AudioBuffer {
                                m_number_channels: UInt32::from(CHANNELS),
                                m_data_byte_size: 0,
                                m_data: core::ptr::null_mut(),
                            }],
                        };
                        write_pod(list, in_data_size, out_data_size, out_data)
                    } else {
                        write_zeroed_bytes(
                            offset_of!(AudioBufferList, m_buffers),
                            in_data_size,
                            out_data_size,
                            out_data,
                        )
                    }
                }
                K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE => write_f64(
                    f64::from(SAMPLE_RATE_HZ),
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_DEVICE_PROPERTY_AVAILABLE_NOMINAL_SAMPLE_RATES => write_pod(
                    AudioValueRange {
                        m_minimum: f64::from(SAMPLE_RATE_HZ),
                        m_maximum: f64::from(SAMPLE_RATE_HZ),
                    },
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET | K_AUDIO_DEVICE_PROPERTY_LATENCY => {
                    write_u32(0, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE => {
                    let frames = inst.device_buffer_frames[slot].load(Ordering::Acquire);
                    write_u32(frames, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE_RANGE => write_pod(
                    AudioValueRange {
                        m_minimum: 64.0,
                        m_maximum: 4096.0,
                    },
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD => write_u32(
                    HAL_ZERO_TIME_STAMP_PERIOD,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_DEVICE_PROPERTY_CLOCK_DOMAIN => {
                    write_u32(0, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_IS_HIDDEN => {
                    write_u32(0, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_RELATED_DEVICES => {
                    write_object_id_list(&[object_id], in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNELS_FOR_STEREO => {
                    write_pod([1_u32, 2_u32], in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_PREFERRED_CHANNEL_LAYOUT => {
                    let layout = PreferredStereoChannelLayout {
                        m_channel_layout_tag: K_AUDIO_CHANNEL_LAYOUT_TAG_USE_CHANNEL_DESCRIPTIONS,
                        m_channel_bitmap: 0,
                        m_number_channel_descriptions: 2,
                        m_channel_descriptions: [
                            AudioChannelDescription {
                                m_channel_label: K_AUDIO_CHANNEL_LABEL_LEFT,
                                m_channel_flags: 0,
                                m_coordinates: [0.0; 3],
                            },
                            AudioChannelDescription {
                                m_channel_label: K_AUDIO_CHANNEL_LABEL_RIGHT,
                                m_channel_flags: 0,
                                m_coordinates: [0.0; 3],
                            },
                        ],
                    };
                    write_pod(layout, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_DEVICE_PROPERTY_ICON => {
                    if let Some(url) = copy_device_icon_url() {
                        let rc = write_pod(url, in_data_size, out_data_size, out_data);
                        if rc != K_AUDIO_HARDWARE_NO_ERROR {
                            unsafe { CFRelease(url) };
                        }
                        rc
                    } else {
                        unsafe { *out_data_size = 0 };
                        K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                    }
                }
                _ => {
                    unsafe { *out_data_size = 0 };
                    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                }
            }
        }
        Some(HalObjectKind::InputStream(slot) | HalObjectKind::OutputStream(slot)) => {
            if this.is_null() || !scope_is_global_or_wildcard(addr.scope) {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
            let present = inst.non_rt.lock().is_ok_and(|g| g.is_device_present(slot));
            if !present {
                unsafe { *out_data_size = 0 };
                return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
            }
            let is_coreaudio_input = slot >= SHM_ARENA_INPUT_SLOTS;
            let asbd = default_stream_asbd();
            match addr.selector {
                K_AUDIO_OBJECT_PROPERTY_BASE_CLASS => write_u32(
                    K_AUDIO_OBJECT_CLASS_ID,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_OBJECT_PROPERTY_CLASS => write_u32(
                    K_AUDIO_STREAM_CLASS_ID,
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_OBJECT_PROPERTY_OWNER => write_u32(
                    slot_to_device_object_id(slot),
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_STREAM_PROPERTY_IS_ACTIVE => {
                    write_u32(1, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_STREAM_PROPERTY_DIRECTION => write_u32(
                    u32::from(is_coreaudio_input),
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                K_AUDIO_STREAM_PROPERTY_TERMINAL_TYPE => {
                    let term = if is_coreaudio_input {
                        K_AUDIO_STREAM_TERMINAL_TYPE_MICROPHONE
                    } else {
                        K_AUDIO_STREAM_TERMINAL_TYPE_SPEAKER
                    };
                    write_u32(term, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_STREAM_PROPERTY_STARTING_CHANNEL => {
                    write_u32(1, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_STREAM_PROPERTY_LATENCY => {
                    write_u32(0, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT
                | K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT => {
                    write_pod(asbd, in_data_size, out_data_size, out_data)
                }
                K_AUDIO_STREAM_PROPERTY_AVAILABLE_VIRTUAL_FORMATS
                | K_AUDIO_STREAM_PROPERTY_AVAILABLE_PHYSICAL_FORMATS => write_pod(
                    AudioStreamRangedDescription {
                        m_format: asbd,
                        m_sample_rate_range: AudioValueRange {
                            m_minimum: f64::from(SAMPLE_RATE_HZ),
                            m_maximum: f64::from(SAMPLE_RATE_HZ),
                        },
                    },
                    in_data_size,
                    out_data_size,
                    out_data,
                ),
                _ => {
                    unsafe { *out_data_size = 0 };
                    K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
                }
            }
        }
        None => {
            if is_name_property(addr) && !this.is_null() {
                let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
                if let Some(name) = inst
                    .non_rt
                    .lock()
                    .ok()
                    .and_then(|g| g.display_names.get(&object_id).cloned())
                {
                    return write_cf_string(&name, in_data_size, out_data_size, out_data);
                }
            }
            unsafe { *out_data_size = 0 };
            K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR
        }
    }
}

unsafe extern "C" fn set_property_data(
    this: *mut c_void,
    object_id: AudioObjectID,
    client_process_id: pid_t,
    address: *const AudioObjectPropertyAddress,
    _qualifier_data_size: UInt32,
    _qualifier_data: *const c_void,
    in_data_size: UInt32,
    in_data: *const c_void,
) -> OSStatus {
    if address.is_null() {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    let addr = unsafe { &*address };
    if !unsafe { object_exists(this, object_id, addr) } {
        return K_AUDIO_HARDWARE_BAD_OBJECT_ERROR;
    }
    if unsafe { has_property(this, object_id, client_process_id, address) } == 0 {
        return K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR;
    }
    match (classify_object_id(object_id), addr.selector) {
        (
            Some(HalObjectKind::InputDevice(slot) | HalObjectKind::OutputDevice(slot)),
            K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
        ) => {
            if in_data.is_null() || (in_data_size as usize) != size_of::<UInt32>() {
                return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
            }
            let frames = unsafe { in_data.cast::<UInt32>().read_unaligned() };
            if !(64..=4096).contains(&frames) {
                return u32::from_be_bytes(*b"nope") as OSStatus;
            }
            let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
            inst.device_buffer_frames[slot].store(frames, Ordering::Release);
            K_AUDIO_HARDWARE_NO_ERROR
        }
        (
            Some(HalObjectKind::InputDevice(_) | HalObjectKind::OutputDevice(_)),
            K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
        ) => {
            if in_data.is_null() || (in_data_size as usize) != size_of::<Float64>() {
                return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
            }
            let rate = unsafe { in_data.cast::<Float64>().read_unaligned() };
            if rate == f64::from(SAMPLE_RATE_HZ) {
                K_AUDIO_HARDWARE_NO_ERROR
            } else {
                K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR
            }
        }
        (
            Some(HalObjectKind::InputStream(_) | HalObjectKind::OutputStream(_)),
            K_AUDIO_STREAM_PROPERTY_VIRTUAL_FORMAT | K_AUDIO_STREAM_PROPERTY_PHYSICAL_FORMAT,
        ) => {
            if in_data.is_null()
                || (in_data_size as usize) != size_of::<AudioStreamBasicDescription>()
            {
                return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR;
            }
            let asbd = unsafe {
                in_data
                    .cast::<AudioStreamBasicDescription>()
                    .read_unaligned()
            };
            if asbd == default_stream_asbd() {
                K_AUDIO_HARDWARE_NO_ERROR
            } else {
                K_AUDIO_DEVICE_UNSUPPORTED_FORMAT_ERROR
            }
        }
        _ => K_AUDIO_HARDWARE_UNKNOWN_PROPERTY_ERROR,
    }
}

unsafe extern "C" fn start_io(
    this: *mut c_void,
    device_id: AudioObjectID,
    _client_id: UInt32,
) -> OSStatus {
    if this.is_null() {
        return K_AUDIO_HARDWARE_NO_ERROR;
    }
    if let Some(HalObjectKind::InputDevice(slot) | HalObjectKind::OutputDevice(slot)) =
        classify_object_id(device_id)
    {
        let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
        let prev = inst.io_running_counts[slot].fetch_add(1, Ordering::AcqRel);
        if prev == 0 {
            let host = inst.host.load(Ordering::Acquire);
            notify_property_selector_changed(
                host,
                device_id,
                K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING,
            );
        }
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn stop_io(
    this: *mut c_void,
    device_id: AudioObjectID,
    _client_id: UInt32,
) -> OSStatus {
    if this.is_null() {
        return K_AUDIO_HARDWARE_NO_ERROR;
    }
    if let Some(HalObjectKind::InputDevice(slot) | HalObjectKind::OutputDevice(slot)) =
        classify_object_id(device_id)
    {
        let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
        if inst.io_running_counts[slot].try_update(Ordering::AcqRel, Ordering::Acquire, |c| {
            (c > 0).then_some(c - 1)
        }) == Ok(1)
        {
            let host = inst.host.load(Ordering::Acquire);
            notify_property_selector_changed(
                host,
                device_id,
                K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING,
            );
        }
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn get_zero_time_stamp(
    this: *mut c_void,
    _device_id: AudioObjectID,
    _client_id: UInt32,
    out_sample_time: *mut Float64,
    out_host_time: *mut UInt64,
    out_seed: *mut UInt64,
) -> OSStatus {
    let (origin, numer, denom) = if this.is_null() {
        (0_u64, 1_u32, 1_u32)
    } else {
        let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
        (
            inst.clock_origin_host_time,
            inst.timebase_numer,
            inst.timebase_denom.max(1),
        )
    };
    let now = unsafe { mach_absolute_time() };
    let elapsed_ticks = now.saturating_sub(origin);
    let elapsed_ns = (u128::from(elapsed_ticks) * u128::from(numer)) / u128::from(denom);
    let period = u128::from(HAL_ZERO_TIME_STAMP_PERIOD);
    let total_samples = (elapsed_ns * u128::from(SAMPLE_RATE_HZ)) / 1_000_000_000_u128;
    let cycle_count = total_samples / period;
    let zero_sample_time = (cycle_count * period) as Float64;
    let boundary_ns = (cycle_count * period * 1_000_000_000_u128) / u128::from(SAMPLE_RATE_HZ);
    let boundary_ticks = (boundary_ns * u128::from(denom)) / u128::from(numer.max(1));
    let zero_host_time = origin.saturating_add(boundary_ticks as u64);

    if !out_sample_time.is_null() {
        unsafe { *out_sample_time = zero_sample_time };
    }
    if !out_host_time.is_null() {
        unsafe { *out_host_time = zero_host_time };
    }
    if !out_seed.is_null() {
        unsafe { *out_seed = 1 };
    }
    K_AUDIO_HARDWARE_NO_ERROR
}

unsafe extern "C" fn will_do_io_operation(
    _this: *mut c_void,
    device_id: AudioObjectID,
    _client_id: UInt32,
    operation_id: UInt32,
    out_will_do: *mut Boolean,
    out_will_do_in_place: *mut Boolean,
) -> OSStatus {
    let supported = match classify_object_id(device_id) {
        Some(HalObjectKind::InputDevice(_)) => {
            operation_id == K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX
        }
        Some(HalObjectKind::OutputDevice(_)) => {
            operation_id == K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT
        }
        _ => false,
    };
    if !out_will_do.is_null() {
        unsafe { *out_will_do = u8::from(supported) };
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

const MAX_HAL_IO_BUFFER_FRAMES: UInt32 = 16384;

unsafe fn read_qualifier_cfstring_ptr(
    qualifier_data_size: UInt32,
    qualifier_data: *const c_void,
) -> Option<*const c_void> {
    if qualifier_data.is_null()
        || (qualifier_data_size as usize) < core::mem::size_of::<*const c_void>()
        || !(qualifier_data as usize).is_multiple_of(core::mem::align_of::<*const c_void>())
    {
        return None;
    }
    Some(unsafe { *(qualifier_data.cast::<*const c_void>()) })
}

fn validated_hal_io_sample_count(
    io_main_buffer: *mut c_void,
    io_buffer_frame_size: UInt32,
) -> Option<usize> {
    if io_main_buffer.is_null()
        || !(io_main_buffer as usize).is_multiple_of(core::mem::align_of::<f32>())
        || io_buffer_frame_size == 0
        || io_buffer_frame_size > MAX_HAL_IO_BUFFER_FRAMES
    {
        return None;
    }
    let sample_count = (io_buffer_frame_size as usize).checked_mul(CHANNELS as usize)?;
    if sample_count > (isize::MAX as usize) / core::mem::size_of::<f32>() {
        return None;
    }
    Some(sample_count)
}

/// Real-time audio callback invoked by `coreaudiod`. Performs zero heap allocations or locks.
unsafe extern "C" fn do_io_operation(
    this: *mut c_void,
    device_id: AudioObjectID,
    _stream_id: AudioObjectID,
    _client_id: UInt32,
    operation_id: UInt32,
    io_buffer_frame_size: UInt32,
    _io_cycle_info: *const AudioServerPlugInIOCycleInfo,
    io_main_buffer: *mut c_void,
    _io_secondary_buffer: *mut c_void,
) -> OSStatus {
    if this.is_null() {
        return K_AUDIO_HARDWARE_NO_ERROR;
    }
    let Some(sample_count) = validated_hal_io_sample_count(io_main_buffer, io_buffer_frame_size)
    else {
        return K_AUDIO_HARDWARE_NO_ERROR;
    };
    let inst = unsafe { &*(this.cast::<VoxidHalDriverInstance>()) };
    let samples =
        unsafe { core::slice::from_raw_parts_mut(io_main_buffer.cast::<f32>(), sample_count) };

    let slot = match classify_object_id(device_id) {
        Some(HalObjectKind::InputDevice(slot)) => Some((slot, DeviceDirection::Input)),
        Some(HalObjectKind::OutputDevice(slot)) => Some((slot, DeviceDirection::Output)),
        _ => None,
    };
    // Count before the load; see `detach_arena` for the order.
    let _in_flight = slot.map(|(slot_idx, _)| IoInFlight::new(&inst.io_in_flight[slot_idx]));
    let arena_ptr = slot.map_or(core::ptr::null_mut(), |_| {
        let arena_ptr = inst.rt_shm_arena.load(Ordering::SeqCst);
        #[cfg(test)]
        detach_tests::after_arena_load();
        arena_ptr
    });
    if let Some((slot_idx, dir)) = slot
        && !arena_ptr.is_null()
    {
        // SAFETY: `arena_ptr` points to a mapped `ShmArenaLayout`. The monitor thread does not
        // unmap it while `_in_flight` counts this operation. All reads use atomic operations.
        let layout = unsafe { &*arena_ptr };
        if layout.header.magic != SHM_ARENA_MAGIC
            || layout.header.protocol_version != SHM_PROTOCOL_VERSION
            || !layout.header.peer_alive.load(Ordering::Acquire)
        {
            samples.fill(0.0_f32);
            return K_AUDIO_HARDWARE_NO_ERROR;
        }
        let name_slot = &layout.device_names[slot_idx];
        if !name_slot.present.load(Ordering::Acquire) || !name_slot.enabled.load(Ordering::Acquire)
        {
            samples.fill(0.0_f32);
            return K_AUDIO_HARDWARE_NO_ERROR;
        }
        let ring_slot = &layout.slots[slot_idx];
        match dir {
            DeviceDirection::Output => {
                // voxid Virtual Output supplies audio into CoreAudio ReadInput
                if operation_id == K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT
                    || operation_id == 0
                {
                    let _ = ring_slot.read_frames_or_silence(samples);
                } else {
                    samples.fill(0.0_f32);
                }
            }
            DeviceDirection::Input => {
                // voxid Virtual Input receives audio from CoreAudio WriteMix
                if operation_id == K_AUDIO_SERVER_PLUGIN_IO_OPERATION_WRITE_MIX || operation_id == 0
                {
                    let _ = ring_slot.write_frames(samples);
                }
            }
        }
        return K_AUDIO_HARDWARE_NO_ERROR;
    }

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

#[cfg(test)]
mod detach_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use voxid::backend::{AudioBackend, AudioFormat, MacOsShmAudioBackend, VirtualDeviceSpec};

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFUUIDCreateFromUUIDBytes(alloc: *const c_void, bytes: CFUUIDBytes) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    static NOTIFIED_CHANGES: StdMutex<Vec<(AudioObjectID, UInt32)>> = StdMutex::new(Vec::new());

    unsafe extern "C" fn record_properties_changed(
        _host: *mut AudioServerPlugInHostInterface,
        object_id: AudioObjectID,
        num_addresses: UInt32,
        addresses: *const AudioObjectPropertyAddress,
    ) -> OSStatus {
        if let Ok(mut guard) = NOTIFIED_CHANGES.lock()
            && !addresses.is_null()
        {
            for i in 0..(num_addresses as usize) {
                let addr = unsafe { *addresses.add(i) };
                guard.push((object_id, addr.selector));
            }
        }
        K_AUDIO_HARDWARE_NO_ERROR
    }

    struct TestDriver {
        inst: *mut c_void,
        vtable: &'static AudioServerPlugInDriverInterface,
        _host: Box<AudioServerPlugInHostInterface>,
    }

    impl Drop for TestDriver {
        fn drop(&mut self) {
            unsafe {
                let _ = (self.vtable.release)(self.inst);
            }
        }
    }

    fn create_test_driver(shm_name: &str) -> TestDriver {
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
        let mut host = Box::new(AudioServerPlugInHostInterface {
            properties_changed: Some(record_properties_changed),
            ..Default::default()
        });
        unsafe {
            set_monitored_shm_name(inst, shm_name);
            let rc = (vtable.initialize)(inst, (&raw mut *host).cast::<c_void>());
            assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
        }
        TestDriver {
            inst,
            vtable,
            _host: host,
        }
    }

    fn setup_shm_with_devices(shm_name: &str) -> MacOsShmAudioBackend {
        let _ = ShmArena::unlink(shm_name);
        let mut backend = MacOsShmAudioBackend::open_named(shm_name).expect("open_named");
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Voxid Virtual In".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(512),
                enabled: true,
            })
            .expect("add input");
        backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(1),
                name: "Voxid Virtual Out".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(512),
                enabled: true,
            })
            .expect("add output");
        backend
    }

    fn teardown_shm(shm_name: &str) {
        let _ = ShmArena::unlink(shm_name);
    }

    #[test]
    fn adr0125_i1_a1_zero_time_stamp_period_meets_coreaudio_minimum() {
        let shm_name = format!("/voxid-t125-i1-{}", std::process::id());
        let _backend = setup_shm_with_devices(&shm_name);
        let drv = create_test_driver(&shm_name);
        let (inst, vtable) = (drv.inst, drv.vtable);
        unsafe { poll_shm_names_once(inst) };

        let dev_id = K_VOXID_INPUT_DEVICE_ID_BASE;
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_DEVICE_PROPERTY_ZERO_TIME_STAMP_PERIOD,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut period: UInt32 = 0;
        let mut out_size: UInt32 = 0;
        let rc = unsafe {
            (vtable.get_property_data)(
                inst,
                dev_id,
                0,
                &addr,
                0,
                core::ptr::null(),
                size_of::<UInt32>() as UInt32,
                &mut out_size,
                (&raw mut period).cast::<c_void>(),
            )
        };
        assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
        assert!(
            period >= 10923,
            "ZeroTimeStampPeriod must be >= 10923, got {period}"
        );
        assert_eq!(period, HAL_ZERO_TIME_STAMP_PERIOD);

        let mut sample_time: Float64 = -1.0;
        let mut host_time: UInt64 = 0;
        let mut seed: UInt64 = 0;
        let rc_ts = unsafe {
            (vtable.get_zero_time_stamp)(
                inst,
                dev_id,
                0,
                &mut sample_time,
                &mut host_time,
                &mut seed,
            )
        };
        assert_eq!(rc_ts, K_AUDIO_HARDWARE_NO_ERROR);
        assert_eq!(
            (sample_time as u64) % u64::from(HAL_ZERO_TIME_STAMP_PERIOD),
            0
        );

        drop(drv);
        teardown_shm(&shm_name);
    }

    #[test]
    fn adr0125_i2_a1_start_stop_io_tracks_device_is_running_and_notifies() {
        let shm_name = format!("/voxid-t125-i2-{}", std::process::id());
        let _backend = setup_shm_with_devices(&shm_name);
        let drv = create_test_driver(&shm_name);
        let (inst, vtable) = (drv.inst, drv.vtable);
        unsafe { poll_shm_names_once(inst) };

        let dev_id = K_VOXID_INPUT_DEVICE_ID_BASE;
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let get_running = || -> UInt32 {
            let mut val: UInt32 = 99;
            let mut out_size: UInt32 = 0;
            let rc = unsafe {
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
            };
            assert_eq!(rc, K_AUDIO_HARDWARE_NO_ERROR);
            val
        };

        assert_eq!(get_running(), 0);
        NOTIFIED_CHANGES.lock().unwrap().clear();

        assert_eq!(
            unsafe { (vtable.start_io)(inst, dev_id, 1) },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(get_running(), 1);
        assert_eq!(
            unsafe { (vtable.start_io)(inst, dev_id, 2) },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(get_running(), 1);
        assert_eq!(
            unsafe { (vtable.stop_io)(inst, dev_id, 1) },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(get_running(), 1);
        assert_eq!(
            unsafe { (vtable.stop_io)(inst, dev_id, 2) },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(get_running(), 0);

        let changes: Vec<_> = NOTIFIED_CHANGES
            .lock()
            .unwrap()
            .iter()
            .copied()
            .filter(|&(id, sel)| id == dev_id && sel == K_AUDIO_DEVICE_PROPERTY_DEVICE_IS_RUNNING)
            .collect();
        assert_eq!(
            changes.len(),
            2,
            "expected 2 DEVICE_IS_RUNNING notifications (0->1 and 1->0), got {changes:?}"
        );

        drop(drv);
        teardown_shm(&shm_name);
    }

    #[test]
    fn adr0152_i5_safety_offset_and_latency_require_io_scope() {
        let shm_name = format!("/voxid-t152-i5-unit-{}", std::process::id());
        let _backend = setup_shm_with_devices(&shm_name);
        let drv = create_test_driver(&shm_name);
        let (inst, vtable) = (drv.inst, drv.vtable);
        unsafe { poll_shm_names_once(inst) };

        for dev_id in [K_VOXID_INPUT_DEVICE_ID_BASE, K_VOXID_OUTPUT_DEVICE_ID_BASE] {
            for selector in [
                K_AUDIO_DEVICE_PROPERTY_SAFETY_OFFSET,
                K_AUDIO_DEVICE_PROPERTY_LATENCY,
            ] {
                let global_addr = AudioObjectPropertyAddress {
                    selector,
                    scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                    element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
                };
                assert_eq!(
                    unsafe { (vtable.has_property)(inst, dev_id, 0, &global_addr) },
                    0,
                    "has_property must be 0 for dev={dev_id} selector={selector:#x} Global scope"
                );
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
                        1,
                        "has_property must be 1 for dev={dev_id} selector={selector:#x} scope={scope:#x}"
                    );
                }
            }
        }

        drop(drv);
        teardown_shm(&shm_name);
    }

    #[test]
    fn adr0125_i4_a1_buffer_frame_size_is_settable_and_validated() {
        let shm_name = format!("/voxid-t125-i4-{}", std::process::id());
        let _backend = setup_shm_with_devices(&shm_name);
        let drv = create_test_driver(&shm_name);
        let (inst, vtable) = (drv.inst, drv.vtable);
        unsafe { poll_shm_names_once(inst) };

        let dev_id = K_VOXID_INPUT_DEVICE_ID_BASE;
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_DEVICE_PROPERTY_BUFFER_FRAME_SIZE,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };

        let mut settable: Boolean = 0;
        assert_eq!(
            unsafe { (vtable.is_property_settable)(inst, dev_id, 0, &addr, &mut settable) },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(settable, 1);

        let new_size: UInt32 = 256;
        assert_eq!(
            unsafe {
                (vtable.set_property_data)(
                    inst,
                    dev_id,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    size_of::<UInt32>() as UInt32,
                    (&raw const new_size).cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );

        let mut got: UInt32 = 0;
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
                    (&raw mut got).cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(got, 256);

        // Out-of-range (32) must fail and keep 256.
        let bad_size: UInt32 = 32;
        assert_ne!(
            unsafe {
                (vtable.set_property_data)(
                    inst,
                    dev_id,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    size_of::<UInt32>() as UInt32,
                    (&raw const bad_size).cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        got = 0;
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
                    (&raw mut got).cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(got, 256);

        // Wrong byte size must return K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR.
        assert_eq!(
            unsafe {
                (vtable.set_property_data)(
                    inst,
                    dev_id,
                    0,
                    &addr,
                    0,
                    core::ptr::null(),
                    2,
                    (&raw const new_size).cast::<c_void>(),
                )
            },
            K_AUDIO_HARDWARE_BAD_OBJECT_SIZE_ERROR
        );

        drop(drv);
        teardown_shm(&shm_name);
    }

    #[test]
    fn adr0125_i5_a1_owned_objects_filters_by_qualifier_class_id() {
        let shm_name = format!("/voxid-t125-i5-{}", std::process::id());
        let _backend = setup_shm_with_devices(&shm_name);
        let drv = create_test_driver(&shm_name);
        let (inst, vtable) = (drv.inst, drv.vtable);
        unsafe { poll_shm_names_once(inst) };

        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_OBJECT_PROPERTY_OWNED_OBJECTS,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };

        // Plugin owned objects with K_AUDIO_STREAM_CLASS_ID qualifier -> 0 bytes / empty.
        let stream_qual = K_AUDIO_STREAM_CLASS_ID;
        let mut size: UInt32 = 999;
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_AUDIO_OBJECT_PLUGIN_OBJECT,
                    0,
                    &addr,
                    size_of::<UInt32>() as UInt32,
                    (&raw const stream_qual).cast::<c_void>(),
                    &mut size,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(size, 0);

        // Plugin owned objects with K_AUDIO_DEVICE_CLASS_ID qualifier -> 2 devices.
        let dev_qual = K_AUDIO_DEVICE_CLASS_ID;
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_AUDIO_OBJECT_PLUGIN_OBJECT,
                    0,
                    &addr,
                    size_of::<UInt32>() as UInt32,
                    (&raw const dev_qual).cast::<c_void>(),
                    &mut size,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(size, (2 * size_of::<AudioObjectID>()) as UInt32);

        // Device owned objects with K_AUDIO_DEVICE_CLASS_ID qualifier -> 0 bytes.
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &addr,
                    size_of::<UInt32>() as UInt32,
                    (&raw const dev_qual).cast::<c_void>(),
                    &mut size,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(size, 0);

        // Device owned objects with K_AUDIO_STREAM_CLASS_ID qualifier -> 1 stream.
        assert_eq!(
            unsafe {
                (vtable.get_property_data_size)(
                    inst,
                    K_VOXID_INPUT_DEVICE_ID_BASE,
                    0,
                    &addr,
                    size_of::<UInt32>() as UInt32,
                    (&raw const stream_qual).cast::<c_void>(),
                    &mut size,
                )
            },
            K_AUDIO_HARDWARE_NO_ERROR
        );
        assert_eq!(size, size_of::<AudioObjectID>() as UInt32);

        drop(drv);
        teardown_shm(&shm_name);
    }

    #[test]
    fn adr0125_i6_a1_plugin_bundle_id_returns_cfstring() {
        let shm_name = format!("/voxid-t125-i6-{}", std::process::id());
        let drv = create_test_driver(&shm_name);
        let (inst, vtable) = (drv.inst, drv.vtable);

        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_PLUGIN_PROPERTY_BUNDLE_ID,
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
        assert_eq!(size, size_of::<*const c_void>() as UInt32);

        let mut cf_str: *const c_void = core::ptr::null();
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
                    size,
                    &mut out_size,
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
        assert_ne!(ok, 0);
        let bundle_id = unsafe { core::ffi::CStr::from_ptr(buf.as_ptr()) }
            .to_str()
            .expect("utf8");
        assert_eq!(bundle_id, DRIVER_BUNDLE_ID);
        unsafe { CFRelease(cf_str) };

        drop(drv);
        teardown_shm(&shm_name);
    }

    #[test]
    fn adr0125_i8_a3_peer_alive_false_clears_devices_and_reconnects_after_unlink() {
        let shm_name = format!("/voxid-t125-i8-{}", std::process::id());
        let _ = ShmArena::unlink(&shm_name);
        let drv = create_test_driver(&shm_name);
        let inst = drv.inst;

        let backend = setup_shm_with_devices(&shm_name);
        let _ = unsafe { poll_shm_names_once(inst) };
        {
            let hal_inst = unsafe { &*(inst.cast::<VoxidHalDriverInstance>()) };
            let guard = hal_inst.non_rt.lock().unwrap();
            assert_eq!(guard.present_device_ids().len(), 2);
        }

        // Drop backend -> sets peer_alive = false.
        drop(backend);
        let _ = unsafe { poll_shm_names_once(inst) };
        {
            let hal_inst = unsafe { &*(inst.cast::<VoxidHalDriverInstance>()) };
            let guard = hal_inst.non_rt.lock().unwrap();
            assert!(
                guard.present_device_ids().is_empty(),
                "present_device_ids must be empty after peer_alive == false"
            );
        }

        // Unlink and recreate SHM with a new device, then poll_shm_names_once must reconnect.
        let _ = ShmArena::unlink(&shm_name);
        let mut backend2 = MacOsShmAudioBackend::open_named(&shm_name).expect("reopen_named");
        backend2
            .add_device(VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Voxid Virtual In Reconnected".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(512),
                enabled: true,
            })
            .expect("add input after reconnect");

        let _ = unsafe { poll_shm_names_once(inst) };
        {
            let hal_inst = unsafe { &*(inst.cast::<VoxidHalDriverInstance>()) };
            let guard = hal_inst.non_rt.lock().unwrap();
            assert_eq!(
                guard.present_device_ids(),
                vec![K_VOXID_INPUT_DEVICE_ID_BASE],
                "reconnected SHM must republish the new device"
            );
        }

        drop(backend2);
        drop(drv);
        teardown_shm(&shm_name);
    }

    #[test]
    fn adr0147_i3_a3_hal_driver_try_open_shm_arena_prefers_posix() {
        if !crate::default_shm::default_shm_allowed("adr0147_i3") {
            return;
        }
        let backend =
            MacOsShmAudioBackend::open_named(SHM_ARENA_NAME).expect("open_named POSIX SHM");
        let (arena, attached_via_file) =
            try_open_shm_arena(SHM_ARENA_NAME).expect("try_open_shm_arena");
        assert!(
            !attached_via_file,
            "try_open_shm_arena(SHM_ARENA_NAME) must attach via POSIX SHM (attached_via_file == false)"
        );
        assert_eq!(arena.header().magic, SHM_ARENA_MAGIC);
        assert_eq!(
            arena.header().engine_pid.load(Ordering::Acquire),
            std::process::id()
        );
        drop(arena);
        drop(backend);
    }

    #[test]
    fn adr0157_i6_a3_hal_qualifier_and_io_buffer_bounds() {
        let mut ptr_storage: [*const c_void; 2] = [core::ptr::null(), core::ptr::null()];
        let sentinel = 0x1234_usize as *const c_void;
        ptr_storage[0] = sentinel;
        let aligned_qual = ptr_storage.as_ptr().cast::<c_void>();
        let unaligned_qual = unsafe { aligned_qual.cast::<u8>().add(1).cast::<c_void>() };
        let ptr_size = core::mem::size_of::<*const c_void>() as UInt32;

        // read_qualifier_cfstring_ptr rejections & acceptance
        unsafe {
            assert_eq!(
                read_qualifier_cfstring_ptr(ptr_size, core::ptr::null()),
                None
            );
            assert_eq!(read_qualifier_cfstring_ptr(ptr_size, unaligned_qual), None);
            assert_eq!(
                read_qualifier_cfstring_ptr(ptr_size.saturating_sub(1), aligned_qual),
                None
            );
            assert_eq!(
                read_qualifier_cfstring_ptr(ptr_size, aligned_qual),
                Some(sentinel)
            );
        }

        // validated_hal_io_sample_count rejections & acceptance
        let mut f32_backing = [0.0f32; 4];
        let aligned_buf = f32_backing.as_mut_ptr().cast::<c_void>();
        let unaligned_buf = unsafe { aligned_buf.cast::<u8>().add(1).cast::<c_void>() };

        assert_eq!(
            validated_hal_io_sample_count(core::ptr::null_mut(), 512),
            None
        );
        assert_eq!(validated_hal_io_sample_count(unaligned_buf, 512), None);
        assert_eq!(validated_hal_io_sample_count(aligned_buf, 0), None);
        assert_eq!(
            validated_hal_io_sample_count(aligned_buf, MAX_HAL_IO_BUFFER_FRAMES + 1),
            None
        );
        assert_eq!(
            validated_hal_io_sample_count(aligned_buf, MAX_HAL_IO_BUFFER_FRAMES),
            Some((MAX_HAL_IO_BUFFER_FRAMES as usize) * (CHANNELS as usize))
        );
    }

    #[test]
    fn adr0157_i6_a3_do_io_operation_returns_safely_on_out_of_bounds_inputs() {
        let shm_name = format!("/voxid-t157-do-io-bounds-{}", std::process::id());
        let drv = create_test_driver(&shm_name);

        let mut f32_backing = [0.75_f32; 8];
        let aligned_buf = f32_backing.as_mut_ptr().cast::<c_void>();
        let unaligned_buf = unsafe { aligned_buf.cast::<u8>().add(1).cast::<c_void>() };

        unsafe {
            // Null `this`
            assert_eq!(
                do_io_operation(
                    core::ptr::null_mut(),
                    K_VOXID_OUTPUT_DEVICE_ID_BASE,
                    0,
                    0,
                    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                    4,
                    core::ptr::null(),
                    aligned_buf,
                    core::ptr::null_mut(),
                ),
                K_AUDIO_HARDWARE_NO_ERROR
            );

            // Null `io_main_buffer`
            assert_eq!(
                do_io_operation(
                    drv.inst,
                    K_VOXID_OUTPUT_DEVICE_ID_BASE,
                    0,
                    0,
                    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                    4,
                    core::ptr::null(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                ),
                K_AUDIO_HARDWARE_NO_ERROR
            );

            // Unaligned `io_main_buffer`
            assert_eq!(
                do_io_operation(
                    drv.inst,
                    K_VOXID_OUTPUT_DEVICE_ID_BASE,
                    0,
                    0,
                    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                    4,
                    core::ptr::null(),
                    unaligned_buf,
                    core::ptr::null_mut(),
                ),
                K_AUDIO_HARDWARE_NO_ERROR
            );

            // Zero `io_buffer_frame_size`
            assert_eq!(
                do_io_operation(
                    drv.inst,
                    K_VOXID_OUTPUT_DEVICE_ID_BASE,
                    0,
                    0,
                    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                    0,
                    core::ptr::null(),
                    aligned_buf,
                    core::ptr::null_mut(),
                ),
                K_AUDIO_HARDWARE_NO_ERROR
            );

            // Oversized `io_buffer_frame_size` (> MAX_HAL_IO_BUFFER_FRAMES)
            assert_eq!(
                do_io_operation(
                    drv.inst,
                    K_VOXID_OUTPUT_DEVICE_ID_BASE,
                    0,
                    0,
                    K_AUDIO_SERVER_PLUGIN_IO_OPERATION_READ_INPUT,
                    MAX_HAL_IO_BUFFER_FRAMES + 1,
                    core::ptr::null(),
                    aligned_buf,
                    core::ptr::null_mut(),
                ),
                K_AUDIO_HARDWARE_NO_ERROR
            );
        }

        // None of the rejected invocations may mutate the backing buffer.
        assert!(f32_backing.iter().all(|&s| (s - 0.75).abs() < f32::EPSILON));
        drop(drv);
        teardown_shm(&shm_name);
    }
}
