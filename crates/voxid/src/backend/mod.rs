//! Virtual audio device backend abstraction and real-time data-plane primitives
//! (docs/adr/0002-virtual-audio-device-backend.md).

pub mod memory;
pub mod ring;
pub mod shm;
pub mod virtual_arena;

#[cfg(all(target_arch = "wasm32", feature = "web-audio"))]
pub mod web_audio;
#[cfg(target_os = "windows")]
pub mod windows;

use std::fmt;

pub use memory::MemoryAudioBackend;
pub use ring::{
    OwnedSharedRing, SHARED_RING_MAGIC, SHARED_RING_VERSION, SharedRing, SharedRingHeader,
};
#[cfg(unix)]
pub use shm::{MacOsShmAudioBackend, ShmArena, ShmDiscoverySnapshot};
pub use shm::{
    SHM_ARENA_INPUT_SLOTS, SHM_ARENA_MAGIC, SHM_ARENA_NAME, SHM_ARENA_OUTPUT_SLOTS,
    SHM_ARENA_TOTAL_SLOTS, SHM_DEVICE_NAME_MAX_BYTES, SHM_FILE_FALLBACK_PATH,
    SHM_HEADER_FLAG_WORLD_RW, SHM_SLOT_FRAMES, ShmArenaHeader, ShmArenaLayout, ShmDeviceNameSlot,
    ShmSlotRegion, shm_name_for_uid, shm_slot_index, truncate_utf8_bytes,
};
pub use virtual_arena::{
    VIRTUAL_RING_FRAMES, VIRTUAL_SLOT_EMPTY, VirtualRingArena, VirtualRingSlot,
};
#[cfg(target_os = "windows")]
pub use windows::{
    DEFAULT_WINDOWS_SHM_NAME, IOCTL_VOXID_ATTACH_SHM, IOCTL_VOXID_DETACH_SHM,
    IOCTL_VOXID_GET_VERSION, IOCTL_VOXID_REMOVE_DEVICE, IOCTL_VOXID_SET_ENABLED,
    IOCTL_VOXID_SYNC_DEVICE, MockWindowsDriverBridge, MockWindowsDriverBridgeState,
    VoxidDeviceEnabledRequest, VoxidDeviceRemoveRequest, VoxidDeviceSyncRequest,
    VoxidDriverVersionInfo, VoxidShmAttachRequest, WindowsDriverBridge, WindowsShmArena,
    WindowsVirtualAudioBackend, build_user_system_sddl,
};

/// Unified handle over Unix (`ShmArena`) and Windows (`WindowsShmArena`) shared memory arenas
/// (ADR 0191).
#[cfg(any(unix, target_os = "windows"))]
#[derive(Clone)]
pub enum SharedShmArena {
    #[cfg(unix)]
    Unix(std::sync::Arc<ShmArena>),
    #[cfg(target_os = "windows")]
    Windows(std::sync::Arc<WindowsShmArena>),
}

#[cfg(any(unix, target_os = "windows"))]
impl SharedShmArena {
    /// Returns the shared memory arena header.
    #[must_use]
    pub fn header(&self) -> &ShmArenaHeader {
        match self {
            #[cfg(unix)]
            Self::Unix(arena) => arena.header(),
            #[cfg(target_os = "windows")]
            Self::Windows(arena) => arena.header(),
        }
    }

    /// Returns a shared reference to slot `index` (`0..SHM_ARENA_TOTAL_SLOTS`), if in range.
    #[must_use]
    pub fn slot(&self, index: usize) -> Option<&ShmSlotRegion> {
        match self {
            #[cfg(unix)]
            Self::Unix(arena) => arena.slot(index),
            #[cfg(target_os = "windows")]
            Self::Windows(arena) => arena.slot(index),
        }
    }

    /// Returns the underlying Unix `Arc<ShmArena>` if this wraps a POSIX arena.
    #[cfg(unix)]
    #[must_use]
    pub fn as_unix(&self) -> Option<&std::sync::Arc<ShmArena>> {
        match self {
            Self::Unix(arena) => Some(arena),
            #[cfg(target_os = "windows")]
            Self::Windows(_) => None,
        }
    }

    /// Returns the underlying Windows `Arc<WindowsShmArena>` if this wraps a Win32 arena.
    #[cfg(target_os = "windows")]
    #[must_use]
    pub fn as_windows(&self) -> Option<&std::sync::Arc<WindowsShmArena>> {
        match self {
            #[cfg(unix)]
            Self::Unix(_) => None,
            Self::Windows(arena) => Some(arena),
        }
    }
}

/// Required sample rate in Hz (48 kHz).
pub const SAMPLE_RATE_HZ: u32 = 48_000;

/// Required channel count (stereo).
pub const CHANNELS: u16 = 2;

/// Default maximum number of virtual input devices.
pub const DEFAULT_MAX_INPUTS: usize = 32;

/// Default maximum number of virtual output devices.
pub const DEFAULT_MAX_OUTPUTS: usize = 32;

/// Stable identifier for a virtual audio device.
/// `Copy` so real-time threads can compare IDs without allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceId(pub u32);

/// Direction of a virtual audio device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceDirection {
    /// Input device feeding audio into the application.
    Input,
    /// Virtual output device supplying audio to external consumers such as OBS Studio.
    Output,
}

/// Lifecycle state of a registered virtual audio device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceLifecycleState {
    /// Registered but detached from audio I/O.
    Disabled,
    /// Actively processing audio I/O.
    Enabled,
    /// Degraded to silence due to peer disconnect or backend fault.
    Faulted,
}

/// Fixed audio format for virtual devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    /// Sample rate in Hz (only `48_000` is accepted).
    pub sample_rate_hz: u32,
    /// Channel count (only `2` is accepted).
    pub channels: u16,
    /// Number of frames processed per audio callback.
    pub frames_per_buffer: usize,
}

impl AudioFormat {
    /// Constructs a standard 48 kHz stereo format with the given buffer size.
    #[must_use]
    pub const fn stereo_48khz(frames_per_buffer: usize) -> Self {
        Self {
            sample_rate_hz: SAMPLE_RATE_HZ,
            channels: CHANNELS,
            frames_per_buffer,
        }
    }

    /// Returns `true` when the format matches the fixed 48 kHz stereo contract.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.sample_rate_hz == SAMPLE_RATE_HZ
            && self.channels == CHANNELS
            && self.frames_per_buffer > 0
    }
}

/// Registration specification for a virtual audio device (control thread).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualDeviceSpec {
    pub id: DeviceId,
    pub name: String,
    pub direction: DeviceDirection,
    pub format: AudioFormat,
    pub enabled: bool,
}

/// Capacity and dynamic-hotplug metadata reported by a backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub max_inputs: usize,
    pub max_outputs: usize,
    pub supports_dynamic_hotplug: bool,
}

/// Errors returned by [`AudioBackend`] control-plane operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioBackendError {
    DuplicateDeviceId(DeviceId),
    CapacityExceeded(DeviceDirection),
    DeviceNotFound(DeviceId),
    UnsupportedFormat(AudioFormat),
    BackendUnavailable(String),
    PermissionDenied(String),
    IpcError(String),
}

impl fmt::Display for AudioBackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateDeviceId(id) => write!(f, "duplicate device id: {}", id.0),
            Self::CapacityExceeded(dir) => write!(f, "device capacity exceeded for {dir:?}"),
            Self::DeviceNotFound(id) => write!(f, "device not found: {}", id.0),
            Self::UnsupportedFormat(fmt_spec) => write!(
                f,
                "unsupported audio format: {} Hz, {} ch, {} frames",
                fmt_spec.sample_rate_hz, fmt_spec.channels, fmt_spec.frames_per_buffer
            ),
            Self::BackendUnavailable(msg) => write!(f, "backend unavailable: {msg}"),
            Self::PermissionDenied(msg) => write!(f, "permission denied: {msg}"),
            Self::IpcError(msg) => write!(f, "IPC error: {msg}"),
        }
    }
}

impl std::error::Error for AudioBackendError {}

/// Platform-agnostic control-plane interface for virtual audio devices.
/// Methods must be called from non-real-time control threads.
pub trait AudioBackend: Send {
    fn capabilities(&self) -> BackendCapabilities;
    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError>;
    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError>;
    fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError>;
    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError>;
    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError>;
    fn list_devices(&self) -> Vec<VirtualDeviceSpec>;

    /// Drains non-fatal warnings emitted by the backend (e.g. daemon disconnect events).
    fn take_warnings(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// Real-time per-device audio buffer view passed to audio callbacks.
/// Contains no heap allocations or locks.
pub struct RealtimeAudioSlice<'a> {
    pub id: DeviceId,
    pub direction: DeviceDirection,
    pub enabled: bool,
    /// Interleaved stereo `f32` samples (length = `frames_per_buffer * 2`).
    pub samples: &'a mut [f32],
}
