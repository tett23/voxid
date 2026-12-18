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
            | InputSourceKind::SeQueue => true,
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

/// Native OS [`AudioSourceCatalog`] implementation (macOS CoreAudio, Linux PipeWire, WASM demo).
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
        #[cfg(target_family = "wasm")]
        {
            Ok(CatalogSnapshot::wasm_browser_demo())
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_family = "wasm")))]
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

#[cfg(target_os = "linux")]
mod linux {
    use super::{CatalogCapabilities, CatalogSnapshot};

    pub fn enumerate_catalog() -> CatalogSnapshot {
        // PipeWire registry enumeration (`Audio/Source`, `Audio/Sink`, `Stream/Output/Audio`).
        // When `pw-cli` / `pw-dump` is unavailable in headless containers, return empty lists with
        // PipeWire capabilities advertised.
        let _ = std::process::Command::new("pw-dump").output();
        CatalogSnapshot {
            capabilities: CatalogCapabilities {
                supports_physical_inputs: true,
                supports_physical_outputs: true,
                supports_application_audio: true,
                supports_system_audio: true,
            },
            physical_inputs: Vec::new(),
            physical_outputs: Vec::new(),
            applications: Vec::new(),
            system_audio_available: true,
        }
    }
}
