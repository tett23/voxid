//! Virtual audio device backend abstraction and real-time data-plane primitives
//! (docs/adr/0002-virtual-audio-device-backend.md).

pub mod shm;
pub mod virtual_arena;

#[cfg(all(target_arch = "wasm32", feature = "web-audio"))]
pub mod web_audio;
#[cfg(target_os = "windows")]
pub mod windows;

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
pub use voxid_shm::{
    AudioBackend, AudioBackendError, AudioFormat, BackendCapabilities, CHANNELS,
    DEFAULT_MAX_INPUTS, DEFAULT_MAX_OUTPUTS, DeviceDirection, DeviceId, DeviceLifecycleState,
    MemoryAudioBackend, OwnedSharedRing, RealtimeAudioSlice, SAMPLE_RATE_HZ, SHARED_RING_MAGIC,
    SHARED_RING_VERSION, SharedRing, SharedRingHeader, VirtualDeviceSpec, memory, ring,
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

    /// Returns `false` while the driver leaves the ring of slot `index` alone.
    #[must_use]
    pub fn is_device_enabled(&self, index: usize) -> bool {
        let slot = match self {
            #[cfg(unix)]
            Self::Unix(arena) => arena.device_name_slot(index),
            #[cfg(target_os = "windows")]
            Self::Windows(arena) => arena.device_name_slot(index),
        };
        slot.is_some_and(|slot| slot.enabled.load(std::sync::atomic::Ordering::Acquire))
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
