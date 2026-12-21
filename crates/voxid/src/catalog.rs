//! Platform-independent audio source and target enumeration catalog (ADR 0013).
//!
//! All [`AudioSourceCatalog`] methods must be called from non-real-time control threads.

use serde::{Deserialize, Serialize};

use crate::backend::AudioBackendError;
use crate::config::{
    AppAudioSelector, InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind,
    VoxidConfig,
};

/// Physical input or output device enumerated by an [`AudioSourceCatalog`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogDeviceEntry {
    pub uid: String,
    pub name: String,
    pub channels: u16,
    pub sample_rate_hz: u32,
    pub is_default: bool,
}

/// Running application audio source enumerated by an [`AudioSourceCatalog`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogAppEntry {
    pub pid: u32,
    pub name: String,
    pub bundle_id: Option<String>,
}

/// Capabilities of the current environment's [`AudioSourceCatalog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CatalogCapabilities {
    pub supports_physical_inputs: bool,
    pub supports_physical_outputs: bool,
    pub supports_application_audio: bool,
    pub supports_system_audio: bool,
}

impl CatalogCapabilities {
    /// Returns `true` if `kind` is supported by this catalog.
    #[must_use]
    pub const fn supports_input_kind(self, kind: InputSourceKind) -> bool {
        match kind {
            InputSourceKind::Virtual
            | InputSourceKind::LoopAudio
            | InputSourceKind::OneShotAudio
            | InputSourceKind::SeQueue
            | InputSourceKind::BgmDeck
            | InputSourceKind::FoleyLoops => true,
            InputSourceKind::PhysicalDevice => self.supports_physical_inputs,
            InputSourceKind::Application => self.supports_application_audio,
            InputSourceKind::SystemAudio => self.supports_system_audio,
        }
    }

    /// Returns `true` if `kind` is supported by this catalog.
    #[must_use]
    pub const fn supports_output_kind(self, kind: OutputTargetKind) -> bool {
        match kind {
            OutputTargetKind::Virtual => true,
            OutputTargetKind::PhysicalDevice => self.supports_physical_outputs,
        }
    }
}

/// Snapshot of available physical devices, applications, and system audio capability.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CatalogSnapshot {
    pub capabilities: CatalogCapabilities,
    pub physical_inputs: Vec<CatalogDeviceEntry>,
    pub physical_outputs: Vec<CatalogDeviceEntry>,
    pub applications: Vec<CatalogAppEntry>,
    pub system_audio_available: bool,
}

impl CatalogSnapshot {
    /// Returns a WASM browser-demo catalog snapshot (only browser input is supported).
    #[must_use]
    pub fn wasm_browser_demo() -> Self {
        Self {
            capabilities: CatalogCapabilities {
                supports_physical_inputs: true,
                supports_physical_outputs: false,
                supports_application_audio: false,
                supports_system_audio: false,
            },
            physical_inputs: vec![CatalogDeviceEntry {
                uid: "browser-default-mic".to_string(),
                name: "Browser Microphone".to_string(),
                channels: 2,
                sample_rate_hz: 48_000,
                is_default: true,
            }],
            physical_outputs: Vec::new(),
            applications: Vec::new(),
            system_audio_available: false,
        }
    }
}

/// Control-plane trait for enumerating audio devices, running apps, and system audio.
pub trait AudioSourceCatalog: Send {
    fn snapshot(&mut self) -> Result<CatalogSnapshot, AudioBackendError>;
}

/// In-memory [`AudioSourceCatalog`] for deterministic tests and headless mocks.
#[derive(Debug, Clone, Default)]
pub struct MockAudioSourceCatalog {
    snapshot: CatalogSnapshot,
}

impl MockAudioSourceCatalog {
    /// Creates a mock catalog returning `snapshot`.
    #[must_use]
    pub fn new(snapshot: CatalogSnapshot) -> Self {
        Self { snapshot }
    }

    /// Replaces the snapshot returned by subsequent calls.
    pub fn set_snapshot(&mut self, snapshot: CatalogSnapshot) {
        self.snapshot = snapshot;
    }
}

impl AudioSourceCatalog for MockAudioSourceCatalog {
    fn snapshot(&mut self) -> Result<CatalogSnapshot, AudioBackendError> {
        let mut out = self.snapshot.clone();
        if !out.capabilities.supports_physical_inputs {
            out.physical_inputs.clear();
        }
        if !out.capabilities.supports_physical_outputs {
            out.physical_outputs.clear();
        }
        if !out.capabilities.supports_application_audio {
            out.applications.clear();
        }
        if !out.capabilities.supports_system_audio {
            out.system_audio_available = false;
        }
        Ok(out)
    }
}

/// Validates capability support and appends an [`InputDevice`] to `config`, returning a new config.
pub fn add_input_from_catalog(
    config: &VoxidConfig,
    catalog: &CatalogSnapshot,
    id: impl Into<String>,
    name: impl Into<String>,
    source_kind: InputSourceKind,
    driver_device: Option<String>,
    app_selector: Option<AppAudioSelector>,
) -> Result<VoxidConfig, AudioBackendError> {
    if !catalog.capabilities.supports_input_kind(source_kind) {
        return Err(AudioBackendError::BackendUnavailable(format!(
            "input source kind {source_kind:?} is not supported in this environment"
        )));
    }
    if source_kind == InputSourceKind::SystemAudio && !catalog.system_audio_available {
        return Err(AudioBackendError::BackendUnavailable(
            "system audio capture is not available".to_string(),
        ));
    }

    let mut next = config.clone();
    next.inputs.push(InputDevice {
        id: id.into(),
        name: name.into(),
        enabled: true,
        source_kind,
        app_selector,
        driver_device,
        audio_file: None,
        gain_db: 0.0,
        pan: 0.0,
        mute: false,
        solo: InputSoloMode::Off,
        phase_invert: false,
        delay_ms: 0.0,
        bypass: false,
        channel_mode: Default::default(),
        eq: Default::default(),
        mute_system_output: false,
    });
    next.validate()
        .map_err(|e| AudioBackendError::IpcError(e.to_string()))?;
    Ok(next)
}

/// Validates capability support and appends an [`OutputDevice`] to `config`, returning a new config.
pub fn add_output_from_catalog(
    config: &VoxidConfig,
    catalog: &CatalogSnapshot,
    id: impl Into<String>,
    name: impl Into<String>,
    target_kind: OutputTargetKind,
    driver_device: Option<String>,
) -> Result<VoxidConfig, AudioBackendError> {
    if !catalog.capabilities.supports_output_kind(target_kind) {
        return Err(AudioBackendError::BackendUnavailable(format!(
            "output target kind {target_kind:?} is not supported in this environment"
        )));
    }

    let mut next = config.clone();
    next.outputs.push(OutputDevice {
        id: id.into(),
        name: name.into(),
        enabled: true,
        target_kind,
        driver_device,
        gain_db: 0.0,
        mute: false,
        monitor: false,
        eq: Default::default(),
    });
    next.validate()
        .map_err(|e| AudioBackendError::IpcError(e.to_string()))?;
    Ok(next)
}

/// Native OS [`AudioSourceCatalog`] implementation (macOS CoreAudio, Linux PipeWire/PulseAudio,
/// Windows WASAPI, WASM demo).
#[derive(Debug, Default)]
pub struct NativeAudioSourceCatalog;

impl NativeAudioSourceCatalog {
    /// Creates a new native catalog instance.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl AudioSourceCatalog for NativeAudioSourceCatalog {
    fn snapshot(&mut self) -> Result<CatalogSnapshot, AudioBackendError> {
        #[cfg(target_os = "macos")]
        {
            Ok(macos::enumerate_catalog())
        }
        #[cfg(target_os = "linux")]
        {
            Ok(linux::enumerate_catalog())
        }
        #[cfg(target_os = "windows")]
        {
            Ok(windows::enumerate_catalog())
        }
        #[cfg(target_family = "wasm")]
        {
            Ok(CatalogSnapshot::wasm_browser_demo())
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "linux",
            target_os = "windows",
            target_family = "wasm"
        )))]
        {
            Ok(CatalogSnapshot::default())
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use core::ffi::{c_char, c_void};
    use std::ptr;

    use super::{CatalogAppEntry, CatalogCapabilities, CatalogDeviceEntry, CatalogSnapshot};

    type AudioObjectID = u32;
    type AudioObjectPropertySelector = u32;
    type AudioObjectPropertyScope = u32;
    type AudioObjectPropertyElement = u32;
    type OSStatus = i32;
    type CFStringRef = *const c_void;

    #[repr(C)]
    struct AudioObjectPropertyAddress {
        selector: AudioObjectPropertySelector,
        scope: AudioObjectPropertyScope,
        element: AudioObjectPropertyElement,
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

    const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
    const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: AudioObjectPropertyElement = 0;
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: AudioObjectPropertyScope =
        u32::from_be_bytes(*b"glob");
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT: AudioObjectPropertyScope =
        u32::from_be_bytes(*b"inpt");
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: AudioObjectPropertyScope =
        u32::from_be_bytes(*b"outp");

    const K_AUDIO_HARDWARE_PROPERTY_DEVICES: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"dev#");
    const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"dIn ");
    const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"dOut");
    const K_AUDIO_HARDWARE_PROPERTY_PROCESS_OBJECT_LIST: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"prs#");

    const K_AUDIO_DEVICE_PROPERTY_DEVICE_UID: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"uid ");
    const K_AUDIO_OBJECT_PROPERTY_NAME: AudioObjectPropertySelector = u32::from_be_bytes(*b"lnam");
    const K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"slay");
    const K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"nsrt");
    const K_AUDIO_PROCESS_PROPERTY_PID: AudioObjectPropertySelector = u32::from_be_bytes(*b"ppid");
    const K_AUDIO_PROCESS_PROPERTY_BUNDLE_ID: AudioObjectPropertySelector =
        u32::from_be_bytes(*b"pbid");

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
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
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFRelease(cf: *const c_void);
    }

    fn cfstring_to_string(cf: CFStringRef) -> Option<String> {
        if cf.is_null() {
            return None;
        }
        let mut buf = [0_i8; 512];
        let ok = unsafe {
            CFStringGetCString(
                cf,
                buf.as_mut_ptr().cast::<c_char>(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        unsafe { CFRelease(cf) };
        if !ok {
            return None;
        }
        let cstr = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr().cast::<c_char>()) };
        Some(cstr.to_string_lossy().into_owned())
    }

    fn get_cfstring_prop(
        obj: AudioObjectID,
        selector: AudioObjectPropertySelector,
        scope: AudioObjectPropertyScope,
    ) -> Option<String> {
        let addr = AudioObjectPropertyAddress {
            selector,
            scope,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut cf: CFStringRef = ptr::null();
        let mut size = size_of::<CFStringRef>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                obj,
                &addr,
                0,
                ptr::null(),
                &mut size,
                (&raw mut cf).cast::<c_void>(),
            )
        };
        if status != 0 {
            return None;
        }
        cfstring_to_string(cf)
    }

    fn get_default_device(selector: AudioObjectPropertySelector) -> Option<AudioObjectID> {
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

    fn get_device_channels(device: AudioObjectID, scope: AudioObjectPropertyScope) -> u16 {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_DEVICE_PROPERTY_STREAM_CONFIGURATION,
            scope,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut size: u32 = 0;
        let status =
            unsafe { AudioObjectGetPropertyDataSize(device, &addr, 0, ptr::null(), &mut size) };
        if status != 0 || size < size_of::<AudioBufferList>() as u32 {
            return 0;
        }
        let mut buf = vec![0_u8; size as usize];
        let status = unsafe {
            AudioObjectGetPropertyData(
                device,
                &addr,
                0,
                ptr::null(),
                &mut size,
                buf.as_mut_ptr().cast::<c_void>(),
            )
        };
        if status != 0 {
            return 0;
        }
        let list = unsafe { &*(buf.as_ptr().cast::<AudioBufferList>()) };
        let count = list.number_buffers as usize;
        let buffers = unsafe { std::slice::from_raw_parts(list.buffers.as_ptr(), count) };
        let total: u32 = buffers.iter().map(|b| b.number_channels).sum();
        total.min(u32::from(u16::MAX)) as u16
    }

    fn get_sample_rate(device: AudioObjectID) -> u32 {
        let addr = AudioObjectPropertyAddress {
            selector: K_AUDIO_DEVICE_PROPERTY_NOMINAL_SAMPLE_RATE,
            scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut rate: f64 = 48_000.0;
        let mut size = size_of::<f64>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                device,
                &addr,
                0,
                ptr::null(),
                &mut size,
                (&raw mut rate).cast::<c_void>(),
            )
        };
        if status == 0 && rate.is_finite() && rate > 0.0 {
            rate.round() as u32
        } else {
            48_000
        }
    }

    fn get_object_list(selector: AudioObjectPropertySelector) -> Vec<AudioObjectID> {
        let addr = AudioObjectPropertyAddress {
            selector,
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
            return Vec::new();
        }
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
        if status == 0 { ids } else { Vec::new() }
    }

    fn supports_process_tap() -> bool {
        let Ok(out) = std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
        else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        let ver = String::from_utf8_lossy(&out.stdout);
        let mut parts = ver.trim().split('.');
        let major = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        let minor = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        major > 14 || (major == 14 && minor >= 2)
    }

    fn enumerate_apps() -> Vec<CatalogAppEntry> {
        let proc_ids = get_object_list(K_AUDIO_HARDWARE_PROPERTY_PROCESS_OBJECT_LIST);
        let mut apps = Vec::new();
        for obj in proc_ids {
            let pid_addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_PROCESS_PROPERTY_PID,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            let mut pid: i32 = 0;
            let mut size = size_of::<i32>() as u32;
            let status = unsafe {
                AudioObjectGetPropertyData(
                    obj,
                    &pid_addr,
                    0,
                    ptr::null(),
                    &mut size,
                    (&raw mut pid).cast::<c_void>(),
                )
            };
            if status != 0 || pid <= 0 {
                continue;
            }
            let bundle_id = get_cfstring_prop(
                obj,
                K_AUDIO_PROCESS_PROPERTY_BUNDLE_ID,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            )
            .filter(|s| !s.is_empty());
            let name = bundle_id
                .as_deref()
                .and_then(|b| b.rsplit('.').next())
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("PID {pid}"), str::to_string);
            apps.push(CatalogAppEntry {
                pid: pid as u32,
                name,
                bundle_id,
            });
        }
        apps
    }

    pub fn enumerate_catalog() -> CatalogSnapshot {
        let tap_supported = supports_process_tap();
        let default_in = get_default_device(K_AUDIO_HARDWARE_PROPERTY_DEFAULT_INPUT_DEVICE);
        let default_out = get_default_device(K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE);

        let mut physical_inputs = Vec::new();
        let mut physical_outputs = Vec::new();

        for dev in get_object_list(K_AUDIO_HARDWARE_PROPERTY_DEVICES) {
            let Some(uid) = get_cfstring_prop(
                dev,
                K_AUDIO_DEVICE_PROPERTY_DEVICE_UID,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            ) else {
                continue;
            };
            let name = get_cfstring_prop(
                dev,
                K_AUDIO_OBJECT_PROPERTY_NAME,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            )
            .unwrap_or_else(|| uid.clone());
            let sample_rate_hz = get_sample_rate(dev);

            let in_ch = get_device_channels(dev, K_AUDIO_OBJECT_PROPERTY_SCOPE_INPUT);
            if in_ch > 0 {
                physical_inputs.push(CatalogDeviceEntry {
                    uid: uid.clone(),
                    name: name.clone(),
                    channels: in_ch,
                    sample_rate_hz,
                    is_default: default_in == Some(dev),
                });
            }

            let out_ch = get_device_channels(dev, K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT);
            if out_ch > 0 {
                physical_outputs.push(CatalogDeviceEntry {
                    uid,
                    name,
                    channels: out_ch,
                    sample_rate_hz,
                    is_default: default_out == Some(dev),
                });
            }
        }

        let applications = if tap_supported {
            enumerate_apps()
        } else {
            Vec::new()
        };

        CatalogSnapshot {
            capabilities: CatalogCapabilities {
                supports_physical_inputs: true,
                supports_physical_outputs: true,
                supports_application_audio: tap_supported,
                supports_system_audio: tap_supported,
            },
            physical_inputs,
            physical_outputs,
            applications,
            system_audio_available: tap_supported,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
mod linux_parse {
    use super::CatalogDeviceEntry;

    #[derive(Debug, Clone, PartialEq)]
    enum JsonVal {
        Null,
        Bool(bool),
        Num(f64),
        Str(String),
        Arr(Vec<JsonVal>),
        Obj(Vec<(String, JsonVal)>),
    }

    impl JsonVal {
        fn get(&self, key: &str) -> Option<&JsonVal> {
            match self {
                Self::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
                _ => None,
            }
        }

        fn as_str(&self) -> Option<&str> {
            match self {
                Self::Str(s) => Some(s.as_str()),
                _ => None,
            }
        }

        fn as_u64(&self) -> Option<u64> {
            match self {
                Self::Num(n) if *n >= 0.0 && n.is_finite() => Some(*n as u64),
                Self::Str(s) => s.trim().parse::<u64>().ok(),
                _ => None,
            }
        }

        fn as_array(&self) -> Option<&[JsonVal]> {
            match self {
                Self::Arr(a) => Some(a.as_slice()),
                _ => None,
            }
        }
    }

    struct JsonParser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> JsonParser<'a> {
        fn new(input: &'a str) -> Self {
            Self {
                bytes: input.as_bytes(),
                pos: 0,
            }
        }

        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }

        fn peek(&mut self) -> Option<u8> {
            self.skip_ws();
            self.bytes.get(self.pos).copied()
        }

        fn next_byte(&mut self) -> Option<u8> {
            let b = self.bytes.get(self.pos).copied()?;
            self.pos += 1;
            Some(b)
        }

        fn parse_value(&mut self) -> Option<JsonVal> {
            match self.peek()? {
                b'n' => self.parse_lit(b"null", JsonVal::Null),
                b't' => self.parse_lit(b"true", JsonVal::Bool(true)),
                b'f' => self.parse_lit(b"false", JsonVal::Bool(false)),
                b'"' => self.parse_string().map(JsonVal::Str),
                b'[' => self.parse_array(),
                b'{' => self.parse_object(),
                b'-' | b'0'..=b'9' => self.parse_number(),
                _ => None,
            }
        }

        fn parse_lit(&mut self, lit: &[u8], val: JsonVal) -> Option<JsonVal> {
            if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
                self.pos += lit.len();
                Some(val)
            } else {
                None
            }
        }

        fn parse_string(&mut self) -> Option<String> {
            if self.next_byte()? != b'"' {
                return None;
            }
            let mut out = String::new();
            while let Some(b) = self.next_byte() {
                match b {
                    b'"' => return Some(out),
                    b'\\' => {
                        let esc = self.next_byte()?;
                        match esc {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            b'b' => out.push('\x08'),
                            b'f' => out.push('\x0c'),
                            b'n' => out.push('\n'),
                            b'r' => out.push('\r'),
                            b't' => out.push('\t'),
                            b'u' => {
                                let hex = self.bytes.get(self.pos..self.pos + 4)?;
                                self.pos += 4;
                                let s = std::str::from_utf8(hex).ok()?;
                                let code = u32::from_str_radix(s, 16).ok()?;
                                if let Some(ch) = char::from_u32(code) {
                                    out.push(ch);
                                }
                            }
                            _ => return None,
                        }
                    }
                    _ => {
                        if b < 0x80 {
                            out.push(b as char);
                        } else {
                            // Reconstruct UTF-8 char from remaining slice.
                            self.pos -= 1;
                            let rest = std::str::from_utf8(&self.bytes[self.pos..]).ok()?;
                            let ch = rest.chars().next()?;
                            out.push(ch);
                            self.pos += ch.len_utf8();
                        }
                    }
                }
            }
            None
        }

        fn parse_number(&mut self) -> Option<JsonVal> {
            let start = self.pos;
            if self.bytes.get(self.pos) == Some(&b'-') {
                self.pos += 1;
            }
            while self.pos < self.bytes.len()
                && matches!(
                    self.bytes[self.pos],
                    b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
                )
            {
                self.pos += 1;
            }
            let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
            s.parse::<f64>().ok().map(JsonVal::Num)
        }

        fn parse_array(&mut self) -> Option<JsonVal> {
            self.next_byte()?; // '['
            let mut items = Vec::new();
            if self.peek() == Some(b']') {
                self.next_byte();
                return Some(JsonVal::Arr(items));
            }
            loop {
                items.push(self.parse_value()?);
                match self.peek()? {
                    b',' => {
                        self.next_byte();
                    }
                    b']' => {
                        self.next_byte();
                        return Some(JsonVal::Arr(items));
                    }
                    _ => return None,
                }
            }
        }

        fn parse_object(&mut self) -> Option<JsonVal> {
            self.next_byte()?; // '{'
            let mut entries = Vec::new();
            if self.peek() == Some(b'}') {
                self.next_byte();
                return Some(JsonVal::Obj(entries));
            }
            loop {
                self.skip_ws();
                let key = self.parse_string()?;
                if self.peek()? != b':' {
                    return None;
                }
                self.next_byte();
                let val = self.parse_value()?;
                entries.push((key, val));
                match self.peek()? {
                    b',' => {
                        self.next_byte();
                    }
                    b'}' => {
                        self.next_byte();
                        return Some(JsonVal::Obj(entries));
                    }
                    _ => return None,
                }
            }
        }
    }

    fn extract_default_node_name(val: &JsonVal) -> Option<String> {
        if let Some(name) = val.get("name").and_then(JsonVal::as_str) {
            return Some(name.to_string());
        }
        val.as_str().map(ToString::to_string)
    }

    /// Parses `pw-dump` JSON output into `(physical_inputs, physical_outputs)`.
    pub fn parse_pw_dump_devices(
        raw: &str,
    ) -> Option<(Vec<CatalogDeviceEntry>, Vec<CatalogDeviceEntry>)> {
        let mut parser = JsonParser::new(raw);
        let root = parser.parse_value()?;
        let items = root.as_array()?;

        let mut default_source: Option<String> = None;
        let mut default_sink: Option<String> = None;

        for item in items {
            if item.get("type").and_then(JsonVal::as_str) == Some("PipeWire:Interface:Metadata")
                && let Some(entries) = item.get("metadata").and_then(JsonVal::as_array)
            {
                for entry in entries {
                    let key = entry.get("key").and_then(JsonVal::as_str);
                    if key == Some("default.audio.source") {
                        default_source = entry.get("value").and_then(extract_default_node_name);
                    } else if key == Some("default.audio.sink") {
                        default_sink = entry.get("value").and_then(extract_default_node_name);
                    }
                }
            }
        }

        let mut inputs = Vec::new();
        let mut outputs = Vec::new();

        for item in items {
            if item.get("type").and_then(JsonVal::as_str) != Some("PipeWire:Interface:Node") {
                continue;
            }
            let Some(props) = item.get("info").and_then(|i| i.get("props")) else {
                continue;
            };
            let Some(media_class) = props.get("media.class").and_then(JsonVal::as_str) else {
                continue;
            };
            if media_class != "Audio/Source" && media_class != "Audio/Sink" {
                continue;
            }
            let Some(uid) = props.get("node.name").and_then(JsonVal::as_str) else {
                continue;
            };
            let name = props
                .get("node.description")
                .or_else(|| props.get("node.nick"))
                .and_then(JsonVal::as_str)
                .unwrap_or(uid);
            let channels = props
                .get("audio.channels")
                .and_then(JsonVal::as_u64)
                .and_then(|c| u16::try_from(c).ok())
                .filter(|&c| c > 0)
                .unwrap_or(2);
            let sample_rate_hz = props
                .get("audio.rate")
                .and_then(JsonVal::as_u64)
                .and_then(|r| u32::try_from(r).ok())
                .filter(|&r| r > 0)
                .unwrap_or(48_000);

            if media_class == "Audio/Source" {
                inputs.push(CatalogDeviceEntry {
                    uid: uid.to_string(),
                    name: name.to_string(),
                    channels,
                    sample_rate_hz,
                    is_default: default_source.as_deref() == Some(uid),
                });
            } else {
                outputs.push(CatalogDeviceEntry {
                    uid: uid.to_string(),
                    name: name.to_string(),
                    channels,
                    sample_rate_hz,
                    is_default: default_sink.as_deref() == Some(uid),
                });
            }
        }

        Some((inputs, outputs))
    }

    /// Parses `pactl info` output into `(default_source, default_sink)`.
    pub fn parse_pactl_info_defaults(raw: &str) -> (Option<String>, Option<String>) {
        let mut default_source = None;
        let mut default_sink = None;
        for line in raw.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Default Source:") {
                let val = rest.trim();
                if !val.is_empty() {
                    default_source = Some(val.to_string());
                }
            } else if let Some(rest) = trimmed.strip_prefix("Default Sink:") {
                let val = rest.trim();
                if !val.is_empty() {
                    default_sink = Some(val.to_string());
                }
            }
        }
        (default_source, default_sink)
    }

    fn parse_sample_spec(spec: &str) -> (u16, u32) {
        let mut channels = 2u16;
        let mut rate = 48_000u32;
        for token in spec.split_whitespace() {
            if let Some(ch_str) = token.strip_suffix("ch")
                && let Ok(ch) = ch_str.parse::<u16>()
                && ch > 0
            {
                channels = ch;
            } else if let Some(hz_str) = token.strip_suffix("Hz")
                && let Ok(hz) = hz_str.parse::<u32>()
                && hz > 0
            {
                rate = hz;
            }
        }
        (channels, rate)
    }

    /// Parses `pactl list sources` or `pactl list sinks` output.
    pub fn parse_pactl_devices(
        raw: &str,
        default_name: Option<&str>,
        exclude_monitors: bool,
    ) -> Vec<CatalogDeviceEntry> {
        let mut devices = Vec::new();
        let mut uid: Option<String> = None;
        let mut name: Option<String> = None;
        let mut channels = 2u16;
        let mut sample_rate_hz = 48_000u32;

        let flush = |uid: &mut Option<String>,
                     name: &mut Option<String>,
                     channels: &mut u16,
                     sample_rate_hz: &mut u32,
                     out: &mut Vec<CatalogDeviceEntry>| {
            if let Some(u) = uid.take() {
                let display = name.take().unwrap_or_else(|| u.clone());
                if !(exclude_monitors && u.ends_with(".monitor")) {
                    out.push(CatalogDeviceEntry {
                        is_default: default_name == Some(u.as_str()),
                        uid: u,
                        name: display,
                        channels: *channels,
                        sample_rate_hz: *sample_rate_hz,
                    });
                }
            } else {
                *name = None;
            }
            *channels = 2;
            *sample_rate_hz = 48_000;
        };

        for line in raw.lines() {
            if !line.starts_with(char::is_whitespace)
                && (line.starts_with("Source #") || line.starts_with("Sink #"))
            {
                flush(
                    &mut uid,
                    &mut name,
                    &mut channels,
                    &mut sample_rate_hz,
                    &mut devices,
                );
                continue;
            }
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Name:") {
                let val = rest.trim();
                if !val.is_empty() {
                    uid = Some(val.to_string());
                }
            } else if let Some(rest) = trimmed.strip_prefix("Description:") {
                let val = rest.trim();
                if !val.is_empty() {
                    name = Some(val.to_string());
                }
            } else if let Some(rest) = trimmed.strip_prefix("Sample Specification:") {
                let (ch, hz) = parse_sample_spec(rest);
                channels = ch;
                sample_rate_hz = hz;
            }
        }
        flush(
            &mut uid,
            &mut name,
            &mut channels,
            &mut sample_rate_hz,
            &mut devices,
        );
        devices
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::process::Command;

    use super::{CatalogCapabilities, CatalogSnapshot, linux_parse};

    fn run_stdout(cmd: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(cmd).args(args).output().ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8(out.stdout).ok()
    }

    pub fn enumerate_catalog() -> CatalogSnapshot {
        let capabilities = CatalogCapabilities {
            supports_physical_inputs: true,
            supports_physical_outputs: true,
            supports_application_audio: true,
            supports_system_audio: true,
        };

        if let Some(pw_json) = run_stdout("pw-dump", &[])
            && let Some((physical_inputs, physical_outputs)) =
                linux_parse::parse_pw_dump_devices(&pw_json)
            && (!physical_inputs.is_empty() || !physical_outputs.is_empty())
        {
            return CatalogSnapshot {
                capabilities,
                physical_inputs,
                physical_outputs,
                applications: Vec::new(),
                system_audio_available: true,
            };
        }

        let (default_source, default_sink) = run_stdout("pactl", &["info"])
            .map(|s| linux_parse::parse_pactl_info_defaults(&s))
            .unwrap_or((None, None));

        let physical_inputs = run_stdout("pactl", &["list", "sources"])
            .map(|s| linux_parse::parse_pactl_devices(&s, default_source.as_deref(), true))
            .unwrap_or_default();

        let physical_outputs = run_stdout("pactl", &["list", "sinks"])
            .map(|s| linux_parse::parse_pactl_devices(&s, default_sink.as_deref(), false))
            .unwrap_or_default();

        CatalogSnapshot {
            capabilities,
            physical_inputs,
            physical_outputs,
            applications: Vec::new(),
            system_audio_available: true,
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use core::ffi::c_void;
    use core::ptr::{null, null_mut};

    use super::{CatalogCapabilities, CatalogDeviceEntry, CatalogSnapshot};

    type HResult = i32;

    const S_OK: HResult = 0;
    const S_FALSE: HResult = 1;
    const RPC_E_CHANGED_MODE: HResult = 0x8001_0106u32 as i32;
    const COINIT_MULTITHREADED: u32 = 0x0;
    const CLSCTX_ALL: u32 = 0x17;
    const DEVICE_STATE_ACTIVE: u32 = 0x0000_0001;
    const E_RENDER: u32 = 0;
    const E_CAPTURE: u32 = 1;
    const E_CONSOLE: u32 = 0;
    const STGM_READ: u32 = 0;
    const VT_LPWSTR: u16 = 31;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PropertyKey {
        fmtid: Guid,
        pid: u32,
    }

    #[repr(C)]
    struct PropVariant {
        vt: u16,
        reserved1: u16,
        reserved2: u16,
        reserved3: u16,
        val_ptr: *mut u16,
        val_extra: usize,
    }

    #[repr(C)]
    struct WaveFormatEx {
        w_format_tag: u16,
        n_channels: u16,
        n_samples_per_sec: u32,
        n_avg_bytes_per_sec: u32,
        n_block_align: u16,
        w_bits_per_sample: u16,
        cb_size: u16,
    }

    const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };

    const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };

    const IID_IAUDIO_CLIENT: Guid = Guid {
        data1: 0x1CB9_AD4C,
        data2: 0xDBFA,
        data3: 0x4C32,
        data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
    };

    const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
        fmtid: Guid {
            data1: 0xA45C_254E,
            data2: 0xDF1C,
            data3: 0x4EFD,
            data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0],
        },
        pid: 14,
    };

    #[repr(C)]
    struct IMMDeviceEnumeratorVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        enum_audio_endpoints: unsafe extern "system" fn(
            *mut c_void,
            u32,
            u32,
            *mut *mut IMMDeviceCollection,
        ) -> HResult,
        get_default_audio_endpoint:
            unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut IMMDevice) -> HResult,
    }

    #[repr(C)]
    struct IMMDeviceEnumerator {
        vtbl: *const IMMDeviceEnumeratorVtbl,
    }

    #[repr(C)]
    struct IMMDeviceCollectionVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult,
        item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut IMMDevice) -> HResult,
    }

    #[repr(C)]
    struct IMMDeviceCollection {
        vtbl: *const IMMDeviceCollectionVtbl,
    }

    #[repr(C)]
    struct IMMDeviceVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        activate: unsafe extern "system" fn(
            *mut c_void,
            *const Guid,
            u32,
            *mut c_void,
            *mut *mut c_void,
        ) -> HResult,
        open_property_store:
            unsafe extern "system" fn(*mut c_void, u32, *mut *mut IPropertyStore) -> HResult,
        get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HResult,
    }

    #[repr(C)]
    struct IMMDevice {
        vtbl: *const IMMDeviceVtbl,
    }

    #[repr(C)]
    struct IPropertyStoreVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult,
        get_at: unsafe extern "system" fn(*mut c_void, u32, *mut PropertyKey) -> HResult,
        get_value:
            unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> HResult,
    }

    #[repr(C)]
    struct IPropertyStore {
        vtbl: *const IPropertyStoreVtbl,
    }

    #[repr(C)]
    struct IAudioClientVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        initialize: *const c_void,
        get_buffer_size: *const c_void,
        get_stream_latency: *const c_void,
        get_current_padding: *const c_void,
        is_format_supported: *const c_void,
        get_mix_format: unsafe extern "system" fn(*mut c_void, *mut *mut WaveFormatEx) -> HResult,
    }

    #[repr(C)]
    struct IAudioClient {
        vtbl: *const IAudioClientVtbl,
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *const c_void, dw_co_init: u32) -> HResult;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HResult;
        fn CoTaskMemFree(pv: *mut c_void);
        fn PropVariantClear(pvar: *mut PropVariant) -> HResult;
    }

    struct ComGuard {
        should_uninit: bool,
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: Paired with successful `CoInitializeEx`.
                unsafe { CoUninitialize() };
            }
        }
    }

    unsafe fn utf16_ptr_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        // SAFETY: `ptr` is a NUL-terminated UTF-16 string from COM.
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: Slice covers `len` valid `u16` code units.
        let slice = unsafe { core::slice::from_raw_parts(ptr, len) };
        String::from_utf16_lossy(slice)
    }

    unsafe fn device_id(dev: *mut IMMDevice) -> Option<String> {
        let mut id_ptr: *mut u16 = null_mut();
        // SAFETY: Valid COM `IMMDevice` pointer.
        let hr = unsafe { ((*(*dev).vtbl).get_id)(dev.cast(), &mut id_ptr) };
        if hr < 0 || id_ptr.is_null() {
            return None;
        }
        // SAFETY: `id_ptr` was allocated by COM and is NUL-terminated.
        let uid = unsafe { utf16_ptr_to_string(id_ptr) };
        // SAFETY: `id_ptr` must be freed with `CoTaskMemFree`.
        unsafe { CoTaskMemFree(id_ptr.cast()) };
        if uid.is_empty() { None } else { Some(uid) }
    }

    unsafe fn device_friendly_name(dev: *mut IMMDevice) -> Option<String> {
        let mut store: *mut IPropertyStore = null_mut();
        // SAFETY: Valid COM `IMMDevice` pointer.
        let hr = unsafe { ((*(*dev).vtbl).open_property_store)(dev.cast(), STGM_READ, &mut store) };
        if hr < 0 || store.is_null() {
            return None;
        }
        let mut pv = PropVariant {
            vt: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            val_ptr: null_mut(),
            val_extra: 0,
        };
        // SAFETY: Valid COM `IPropertyStore` pointer.
        let hr_val = unsafe {
            ((*(*store).vtbl).get_value)(store.cast(), &PKEY_DEVICE_FRIENDLY_NAME, &mut pv)
        };
        let out = if hr_val >= 0 && pv.vt == VT_LPWSTR && !pv.val_ptr.is_null() {
            // SAFETY: `VT_LPWSTR` stores a NUL-terminated UTF-16 pointer in `val_ptr`.
            let s = unsafe { utf16_ptr_to_string(pv.val_ptr) };
            if s.is_empty() { None } else { Some(s) }
        } else {
            None
        };
        // SAFETY: Clean up `PropVariant` and release `IPropertyStore`.
        unsafe {
            PropVariantClear(&mut pv);
            ((*(*store).vtbl).release)(store.cast());
        }
        out
    }

    unsafe fn device_mix_format(dev: *mut IMMDevice) -> (u16, u32) {
        let mut client: *mut IAudioClient = null_mut();
        // SAFETY: Valid COM `IMMDevice` pointer.
        let hr = unsafe {
            ((*(*dev).vtbl).activate)(
                dev.cast(),
                &IID_IAUDIO_CLIENT,
                CLSCTX_ALL,
                null_mut(),
                (&mut client as *mut *mut IAudioClient).cast(),
            )
        };
        if hr < 0 || client.is_null() {
            return (2, 48_000);
        }
        let mut fmt_ptr: *mut WaveFormatEx = null_mut();
        // SAFETY: Valid COM `IAudioClient` pointer.
        let hr_fmt = unsafe { ((*(*client).vtbl).get_mix_format)(client.cast(), &mut fmt_ptr) };
        let res = if hr_fmt >= 0 && !fmt_ptr.is_null() {
            // SAFETY: `fmt_ptr` points to a valid `WaveFormatEx`.
            let fmt = unsafe { &*fmt_ptr };
            let ch = if fmt.n_channels > 0 {
                fmt.n_channels
            } else {
                2
            };
            let rate = if fmt.n_samples_per_sec > 0 {
                fmt.n_samples_per_sec
            } else {
                48_000
            };
            // SAFETY: `fmt_ptr` must be freed with `CoTaskMemFree`.
            unsafe { CoTaskMemFree(fmt_ptr.cast()) };
            (ch, rate)
        } else {
            (2, 48_000)
        };
        // SAFETY: Release `IAudioClient`.
        unsafe { ((*(*client).vtbl).release)(client.cast()) };
        res
    }

    unsafe fn enumerate_flow(
        enumerator: *mut IMMDeviceEnumerator,
        data_flow: u32,
    ) -> Vec<CatalogDeviceEntry> {
        let mut default_dev: *mut IMMDevice = null_mut();
        let default_id = if unsafe {
            ((*(*enumerator).vtbl).get_default_audio_endpoint)(
                enumerator.cast(),
                data_flow,
                E_CONSOLE,
                &mut default_dev,
            )
        } >= 0
            && !default_dev.is_null()
        {
            let id = unsafe { device_id(default_dev) };
            unsafe { ((*(*default_dev).vtbl).release)(default_dev.cast()) };
            id
        } else {
            None
        };

        let mut collection: *mut IMMDeviceCollection = null_mut();
        let hr = unsafe {
            ((*(*enumerator).vtbl).enum_audio_endpoints)(
                enumerator.cast(),
                data_flow,
                DEVICE_STATE_ACTIVE,
                &mut collection,
            )
        };
        if hr < 0 || collection.is_null() {
            return Vec::new();
        }

        let mut count: u32 = 0;
        let hr_cnt = unsafe { ((*(*collection).vtbl).get_count)(collection.cast(), &mut count) };
        let mut entries = Vec::new();
        if hr_cnt >= 0 {
            for idx in 0..count {
                let mut dev: *mut IMMDevice = null_mut();
                let hr_item =
                    unsafe { ((*(*collection).vtbl).item)(collection.cast(), idx, &mut dev) };
                if hr_item < 0 || dev.is_null() {
                    continue;
                }
                if let Some(uid) = unsafe { device_id(dev) } {
                    let name = unsafe { device_friendly_name(dev) }.unwrap_or_else(|| uid.clone());
                    let (channels, sample_rate_hz) = unsafe { device_mix_format(dev) };
                    entries.push(CatalogDeviceEntry {
                        is_default: default_id.as_deref() == Some(uid.as_str()),
                        uid,
                        name,
                        channels,
                        sample_rate_hz,
                    });
                }
                unsafe { ((*(*dev).vtbl).release)(dev.cast()) };
            }
        }
        unsafe { ((*(*collection).vtbl).release)(collection.cast()) };
        entries
    }

    pub fn enumerate_catalog() -> CatalogSnapshot {
        let capabilities = CatalogCapabilities {
            supports_physical_inputs: true,
            supports_physical_outputs: true,
            supports_application_audio: false,
            supports_system_audio: false,
        };

        // SAFETY: `CoInitializeEx` initializes COM on the current thread.
        let hr_init = unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED) };
        let should_uninit = hr_init == S_OK || hr_init == S_FALSE;
        if hr_init < 0 && hr_init != RPC_E_CHANGED_MODE {
            return CatalogSnapshot {
                capabilities,
                ..CatalogSnapshot::default()
            };
        }
        let _guard = ComGuard { should_uninit };

        let mut enumerator: *mut IMMDeviceEnumerator = null_mut();
        // SAFETY: Creates the system `MMDeviceEnumerator` COM singleton.
        let hr_create = unsafe {
            CoCreateInstance(
                &CLSID_MM_DEVICE_ENUMERATOR,
                null_mut(),
                CLSCTX_ALL,
                &IID_IMM_DEVICE_ENUMERATOR,
                (&mut enumerator as *mut *mut IMMDeviceEnumerator).cast(),
            )
        };
        if hr_create < 0 || enumerator.is_null() {
            return CatalogSnapshot {
                capabilities,
                ..CatalogSnapshot::default()
            };
        }

        // SAFETY: `enumerator` is a valid `IMMDeviceEnumerator` COM pointer.
        let physical_inputs = unsafe { enumerate_flow(enumerator, E_CAPTURE) };
        let physical_outputs = unsafe { enumerate_flow(enumerator, E_RENDER) };
        unsafe { ((*(*enumerator).vtbl).release)(enumerator.cast()) };

        CatalogSnapshot {
            capabilities,
            physical_inputs,
            physical_outputs,
            applications: Vec::new(),
            system_audio_available: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::linux_parse::{
        parse_pactl_devices, parse_pactl_info_defaults, parse_pw_dump_devices,
    };

    #[test]
    fn parse_pw_dump_extracts_sources_sinks_and_defaults() {
        let json = r#"[
          {
            "id": 10,
            "type": "PipeWire:Interface:Metadata",
            "metadata": [
              { "key": "default.audio.sink", "value": { "name": "voxid_ci_sink" } },
              { "key": "default.audio.source", "value": { "name": "voxid_ci_source" } }
            ]
          },
          {
            "id": 20,
            "type": "PipeWire:Interface:Node",
            "info": {
              "props": {
                "media.class": "Audio/Sink",
                "node.name": "voxid_ci_sink",
                "node.description": "Voxid CI Sink",
                "audio.channels": 2,
                "audio.rate": 48000
              }
            }
          },
          {
            "id": 21,
            "type": "PipeWire:Interface:Node",
            "info": {
              "props": {
                "media.class": "Audio/Source",
                "node.name": "voxid_ci_source",
                "node.description": "Voxid CI Source",
                "audio.channels": 1,
                "audio.rate": 44100
              }
            }
          }
        ]"#;

        let (inputs, outputs) = parse_pw_dump_devices(json).expect("valid pw-dump JSON");
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].uid, "voxid_ci_source");
        assert_eq!(inputs[0].name, "Voxid CI Source");
        assert_eq!(inputs[0].channels, 1);
        assert_eq!(inputs[0].sample_rate_hz, 44_100);
        assert!(inputs[0].is_default);

        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].uid, "voxid_ci_sink");
        assert_eq!(outputs[0].name, "Voxid CI Sink");
        assert_eq!(outputs[0].channels, 2);
        assert_eq!(outputs[0].sample_rate_hz, 48_000);
        assert!(outputs[0].is_default);
    }

    #[test]
    fn parse_pactl_sources_and_sinks_filters_monitors_and_marks_defaults() {
        let info = "Server Name: pulseaudio\nDefault Sink: voxid_ci_sink\nDefault Source: voxid_ci_source\n";
        let (def_src, def_sink) = parse_pactl_info_defaults(info);
        assert_eq!(def_src.as_deref(), Some("voxid_ci_source"));
        assert_eq!(def_sink.as_deref(), Some("voxid_ci_sink"));

        let sources_raw = "\
Source #0
\tState: IDLE
\tName: voxid_ci_sink.monitor
\tDescription: Monitor of VoxidCISink
\tSample Specification: s16le 2ch 44100Hz
Source #1
\tState: IDLE
\tName: voxid_ci_source
\tDescription: Virtual Source VoxidCISource
\tSample Specification: float32le 2ch 48000Hz
";
        let inputs = parse_pactl_devices(sources_raw, def_src.as_deref(), true);
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].uid, "voxid_ci_source");
        assert_eq!(inputs[0].name, "Virtual Source VoxidCISource");
        assert_eq!(inputs[0].channels, 2);
        assert_eq!(inputs[0].sample_rate_hz, 48_000);
        assert!(inputs[0].is_default);

        let sinks_raw = "\
Sink #0
\tState: IDLE
\tName: voxid_ci_sink
\tDescription: VoxidCISink
\tSample Specification: s16le 2ch 48000Hz
";
        let outputs = parse_pactl_devices(sinks_raw, def_sink.as_deref(), false);
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].uid, "voxid_ci_sink");
        assert!(outputs[0].is_default);
    }
}
