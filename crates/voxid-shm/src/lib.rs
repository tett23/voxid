//! Shared memory layout and ring buffers shared by `voxid` and `Voxid.driver`
//! (docs/adr/0249-split-shared-memory-crate-from-core.md).
//!
//! Changes here can change the bytes of `Voxid.driver`, and then an update restarts
//! `coreaudiod`. Keep code that the driver does not use in `voxid`.

pub mod memory;
pub mod ring;
pub mod shm;

use std::fmt;

pub use memory::MemoryAudioBackend;
pub use ring::{
    OwnedSharedRing, SHARED_RING_MAGIC, SHARED_RING_VERSION, SharedRing, SharedRingHeader,
};
#[cfg(unix)]
pub use shm::ShmArena;
pub use shm::{
    SHM_ARENA_INPUT_SLOTS, SHM_ARENA_MAGIC, SHM_ARENA_NAME, SHM_ARENA_OUTPUT_SLOTS,
    SHM_ARENA_TOTAL_SLOTS, SHM_DEVICE_NAME_MAX_BYTES, SHM_FILE_FALLBACK_PATH,
    SHM_HEADER_FLAG_WORLD_RW, SHM_SLOT_FRAMES, ShmArenaHeader, ShmArenaLayout, ShmDeviceNameSlot,
    ShmSlotRegion, shm_name_for_uid, shm_slot_index, truncate_utf8_bytes,
};

/// Shared-memory protocol version written into `ShmArenaHeader::protocol_version` (ADR 0002 / ADR 0050 / ADR 0106).
pub const SHM_PROTOCOL_VERSION: u32 = 3;

/// Expected `CFBundleIdentifier` for the macOS HAL driver bundle.
pub const DRIVER_BUNDLE_ID: &str = "com.github.tett23.voxid.driver";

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
