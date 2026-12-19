//! Windows virtual audio device backend using Win32 named shared memory
//! (docs/adr/0107-sync-virtual-devices-linux-and-windows-ci.md,
//! docs/adr/0191-windows-virtual-audio-driver-and-terminal-free-installer.md).
//!
//! Synchronizes 32 virtual input / 32 virtual output slots (generation counter,
//! presence/enabled flags, and UTF-8 display names) via `CreateFileMappingW` /
//! `MapViewOfFile` protected by a `SYSTEM` + current-user SID DACL, and forwards
//! non-privileged dynamic device updates through [`WindowsDriverBridge`] IOCTLs.
//! Degrades gracefully to in-memory slot management when no Windows virtual audio
//! driver is installed or shared memory is unavailable, and outputs silence when
//! detached or when peer/protocol invariants fail.

use core::ffi::c_void;
use core::sync::atomic::{Ordering, fence};
use std::sync::{Arc, Mutex};

pub use super::SharedShmArena;
use super::ring::{SHARED_RING_MAGIC, SHARED_RING_VERSION};
use super::shm::{
    SHM_ARENA_INPUT_SLOTS, SHM_ARENA_MAGIC, SHM_ARENA_OUTPUT_SLOTS, SHM_ARENA_TOTAL_SLOTS,
    SHM_DEVICE_NAME_MAX_BYTES, ShmArenaHeader, ShmArenaLayout, ShmSlotRegion, shm_slot_index,
    truncate_utf8_bytes,
};
use super::{
    AudioBackend, AudioBackendError, BackendCapabilities, DeviceDirection, DeviceId,
    DeviceLifecycleState, MemoryAudioBackend, RealtimeAudioSlice, VirtualDeviceSpec,
};
use crate::driver::SHM_PROTOCOL_VERSION;

/// Default Win32 named shared memory mapping for the Windows virtual audio backend.
pub const DEFAULT_WINDOWS_SHM_NAME: &str = "Local\\voxid-shm-v1";

/// Windows control device IOCTL codes (`METHOD_BUFFERED`, `FILE_READ_DATA | FILE_WRITE_DATA`).
pub const IOCTL_VOXID_GET_VERSION: u32 = 0x0022_E000;
pub const IOCTL_VOXID_ATTACH_SHM: u32 = 0x0022_E004;
pub const IOCTL_VOXID_DETACH_SHM: u32 = 0x0022_E008;
pub const IOCTL_VOXID_SYNC_DEVICE: u32 = 0x0022_E00C;
pub const IOCTL_VOXID_REMOVE_DEVICE: u32 = 0x0022_E010;
pub const IOCTL_VOXID_SET_ENABLED: u32 = 0x0022_E014;

/// Version and slot-capacity payload returned by `IOCTL_VOXID_GET_VERSION`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidDriverVersionInfo {
    pub protocol_version: u32,
    pub max_input_slots: u16,
    pub max_output_slots: u16,
    pub driver_major: u16,
    pub driver_minor: u16,
    pub driver_patch: u16,
    pub reserved: u16,
}

/// Request payload sent to `IOCTL_VOXID_ATTACH_SHM`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidShmAttachRequest {
    pub magic: u32,
    pub protocol_version: u32,
    pub layout_size: u64,
    /// User-mode section `HANDLE` zero-extended to 64 bits.
    pub shm_handle: u64,
    pub engine_pid: u32,
    pub reserved: u32,
}

/// Request payload sent to `IOCTL_VOXID_SYNC_DEVICE`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidDeviceSyncRequest {
    pub slot_index: u32,
    pub device_id: u32,
    /// `0` = Input, `1` = Output.
    pub direction: u8,
    pub enabled: u8,
    pub reserved: [u8; 2],
    pub name_len: u32,
    pub name_utf8: [u8; SHM_DEVICE_NAME_MAX_BYTES],
}

/// Request payload sent to `IOCTL_VOXID_REMOVE_DEVICE`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidDeviceRemoveRequest {
    pub slot_index: u32,
    pub device_id: u32,
}

/// Request payload sent to `IOCTL_VOXID_SET_ENABLED`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxidDeviceEnabledRequest {
    pub slot_index: u32,
    pub device_id: u32,
    pub enabled: u8,
    pub reserved: [u8; 3],
}

/// IOCTL boundary between the user-mode engine and the Windows virtual audio driver.
pub trait WindowsDriverBridge: Send {
    fn probe_version(&mut self) -> Result<VoxidDriverVersionInfo, AudioBackendError>;
    fn attach_shm(&mut self, req: &VoxidShmAttachRequest) -> Result<(), AudioBackendError>;
    fn detach_shm(&mut self) -> Result<(), AudioBackendError>;
    fn sync_device(&mut self, req: &VoxidDeviceSyncRequest) -> Result<(), AudioBackendError>;
    fn remove_device(&mut self, req: &VoxidDeviceRemoveRequest) -> Result<(), AudioBackendError>;
    fn set_device_enabled(
        &mut self,
        req: &VoxidDeviceEnabledRequest,
    ) -> Result<(), AudioBackendError>;
}

/// Recorded state for [`MockWindowsDriverBridge`].
#[derive(Debug, Default, Clone)]
pub struct MockWindowsDriverBridgeState {
    pub version_info: Option<VoxidDriverVersionInfo>,
    pub attached_requests: Vec<VoxidShmAttachRequest>,
    pub synced_devices: Vec<VoxidDeviceSyncRequest>,
    pub removed_devices: Vec<VoxidDeviceRemoveRequest>,
    pub enabled_requests: Vec<VoxidDeviceEnabledRequest>,
    pub detach_count: usize,
    pub fail_attach_error: Option<String>,
    pub fail_sync_error: Option<String>,
    pub fail_remove_error: Option<String>,
    pub fail_enabled_error: Option<String>,
}

/// In-memory mock implementation of [`WindowsDriverBridge`] for CI and unit tests.
pub struct MockWindowsDriverBridge {
    state: Arc<Mutex<MockWindowsDriverBridgeState>>,
}

impl MockWindowsDriverBridge {
    /// Creates a mock bridge sharing `state`.
    #[must_use]
    pub fn new(state: Arc<Mutex<MockWindowsDriverBridgeState>>) -> Self {
        Self { state }
    }

    /// Returns a cloned handle to the shared mock state.
    #[must_use]
    pub fn state(&self) -> Arc<Mutex<MockWindowsDriverBridgeState>> {
        Arc::clone(&self.state)
    }
}

impl WindowsDriverBridge for MockWindowsDriverBridge {
    fn probe_version(&mut self) -> Result<VoxidDriverVersionInfo, AudioBackendError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| AudioBackendError::IpcError("mock bridge mutex poisoned".to_string()))?;
        guard.version_info.ok_or_else(|| {
            AudioBackendError::BackendUnavailable(
                "mock Windows virtual audio driver is not installed".to_string(),
            )
        })
    }

    fn attach_shm(&mut self, req: &VoxidShmAttachRequest) -> Result<(), AudioBackendError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| AudioBackendError::IpcError("mock bridge mutex poisoned".to_string()))?;
        if let Some(err) = guard.fail_attach_error.clone() {
            return Err(AudioBackendError::IpcError(err));
        }
        guard.attached_requests.push(*req);
        Ok(())
    }

    fn detach_shm(&mut self) -> Result<(), AudioBackendError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| AudioBackendError::IpcError("mock bridge mutex poisoned".to_string()))?;
        guard.detach_count = guard.detach_count.saturating_add(1);
        Ok(())
    }

    fn sync_device(&mut self, req: &VoxidDeviceSyncRequest) -> Result<(), AudioBackendError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| AudioBackendError::IpcError("mock bridge mutex poisoned".to_string()))?;
        if let Some(err) = guard.fail_sync_error.clone() {
            return Err(AudioBackendError::IpcError(err));
        }
        guard.synced_devices.push(*req);
        Ok(())
    }

    fn remove_device(&mut self, req: &VoxidDeviceRemoveRequest) -> Result<(), AudioBackendError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| AudioBackendError::IpcError("mock bridge mutex poisoned".to_string()))?;
        if let Some(err) = guard.fail_remove_error.clone() {
            return Err(AudioBackendError::IpcError(err));
        }
        guard.removed_devices.push(*req);
        Ok(())
    }

    fn set_device_enabled(
        &mut self,
        req: &VoxidDeviceEnabledRequest,
    ) -> Result<(), AudioBackendError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| AudioBackendError::IpcError("mock bridge mutex poisoned".to_string()))?;
        if let Some(err) = guard.fail_enabled_error.clone() {
            return Err(AudioBackendError::IpcError(err));
        }
        guard.enabled_requests.push(*req);
        Ok(())
    }
}

/// Validates `user_sid` and builds an explicit DACL SDDL granting full access only to
/// `NT AUTHORITY\SYSTEM` (`SY`) and `user_sid`.
pub fn build_user_system_sddl(user_sid: &str) -> Result<String, AudioBackendError> {
    if !is_valid_windows_sid(user_sid) {
        return Err(AudioBackendError::PermissionDenied(format!(
            "invalid Windows user SID `{user_sid}` for shared memory DACL"
        )));
    }
    Ok(format!("D:P(A;;GA;;;SY)(A;;GA;;;{user_sid})"))
}

fn is_valid_windows_sid(sid: &str) -> bool {
    let Some(rest) = sid.strip_prefix("S-1-") else {
        return false;
    };
    let mut parts = rest.split('-');
    let Some(authority) = parts.next() else {
        return false;
    };
    if authority.is_empty() || !authority.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut sub_count = 0usize;
    for part in parts {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        sub_count += 1;
    }
    sub_count >= 1
}

const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;
const PAGE_READWRITE: u32 = 0x04;
const FILE_MAP_ALL_ACCESS: u32 = 0x000F_001F;
const ERROR_ALREADY_EXISTS: u32 = 183;
const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_USER_INFO_CLASS: u32 = 1;
const SDDL_REVISION_1: u32 = 1;

#[repr(C)]
struct SecurityAttributes {
    n_length: u32,
    lp_security_descriptor: *mut c_void,
    b_inherit_handle: i32,
}

#[repr(C)]
struct SidAndAttributes {
    sid: *mut c_void,
    attributes: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileMappingW(
        hFile: *mut c_void,
        lpFileMappingAttributes: *const SecurityAttributes,
        flProtect: u32,
        dwMaximumSizeHigh: u32,
        dwMaximumSizeLow: u32,
        lpName: *const u16,
    ) -> *mut c_void;

    fn MapViewOfFile(
        hFileMappingObject: *mut c_void,
        dwDesiredAccess: u32,
        dwFileOffsetHigh: u32,
        dwFileOffsetLow: u32,
        dwNumberOfBytesToMap: usize,
    ) -> *mut c_void;

    fn UnmapViewOfFile(lpBaseAddress: *const c_void) -> i32;
    fn CloseHandle(hObject: *mut c_void) -> i32;
    fn GetLastError() -> u32;
    fn GetCurrentProcess() -> *mut c_void;
    fn LocalFree(hMem: *mut c_void) -> *mut c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(
        process_handle: *mut c_void,
        desired_access: u32,
        token_handle: *mut *mut c_void,
    ) -> i32;

    fn GetTokenInformation(
        token_handle: *mut c_void,
        token_information_class: u32,
        token_information: *mut c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> i32;

    fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> i32;

    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string_security_descriptor: *const u16,
        string_sd_revision: u32,
        security_descriptor: *mut *mut c_void,
        security_descriptor_size: *mut u32,
    ) -> i32;
}

struct LocalAllocGuard(*mut c_void);

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by a Win32 API documented to release via `LocalFree`.
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

struct HandleGuard(*mut c_void);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned Win32 kernel handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn current_process_user_sid() -> Result<String, AudioBackendError> {
    unsafe {
        let mut token: *mut c_void = core::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(AudioBackendError::PermissionDenied(format!(
                "OpenProcessToken failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let _token_guard = HandleGuard(token);

        let mut required: u32 = 0;
        let _ = GetTokenInformation(
            token,
            TOKEN_USER_INFO_CLASS,
            core::ptr::null_mut(),
            0,
            &mut required,
        );
        if required == 0 {
            return Err(AudioBackendError::PermissionDenied(format!(
                "GetTokenInformation size probe failed: {}",
                std::io::Error::last_os_error()
            )));
        }

        let mut buf = vec![0u64; (required as usize).div_ceil(core::mem::size_of::<u64>())];
        if GetTokenInformation(
            token,
            TOKEN_USER_INFO_CLASS,
            buf.as_mut_ptr().cast::<c_void>(),
            required,
            &mut required,
        ) == 0
        {
            return Err(AudioBackendError::PermissionDenied(format!(
                "GetTokenInformation(TokenUser) failed: {}",
                std::io::Error::last_os_error()
            )));
        }

        let token_user = &*(buf.as_ptr().cast::<SidAndAttributes>());
        let mut sid_str_ptr: *mut u16 = core::ptr::null_mut();
        if ConvertSidToStringSidW(token_user.sid, &mut sid_str_ptr) == 0 || sid_str_ptr.is_null() {
            return Err(AudioBackendError::PermissionDenied(format!(
                "ConvertSidToStringSidW failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let _sid_guard = LocalAllocGuard(sid_str_ptr.cast::<c_void>());

        let mut len = 0usize;
        while *sid_str_ptr.add(len) != 0 {
            len += 1;
        }
        let slice = core::slice::from_raw_parts(sid_str_ptr, len);
        Ok(String::from_utf16_lossy(slice))
    }
}

fn security_descriptor_from_sddl(sddl: &str) -> Result<LocalAllocGuard, AudioBackendError> {
    let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(core::iter::once(0)).collect();
    let mut sd: *mut c_void = core::ptr::null_mut();
    // SAFETY: `wide_sddl` is NUL-terminated UTF-16 and `sd` is populated by Advapi32.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            core::ptr::null_mut(),
        )
    };
    if ok == 0 || sd.is_null() {
        return Err(AudioBackendError::PermissionDenied(format!(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW({sddl}) failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(LocalAllocGuard(sd))
}

struct Win32ShmMapping {
    handle: *mut c_void,
    ptr: *mut ShmArenaLayout,
    sddl: String,
}

// SAFETY: `Win32ShmMapping` owns a valid Win32 file mapping view whose fields are synchronized atomically.
unsafe impl Send for Win32ShmMapping {}
// SAFETY: Concurrent access to `ShmArenaLayout` uses atomic operations.
unsafe impl Sync for Win32ShmMapping {}

impl Win32ShmMapping {
    fn create_or_open(name: &str) -> Result<Self, AudioBackendError> {
        if name.is_empty() || name.contains('\0') {
            return Err(AudioBackendError::IpcError(
                "invalid Windows shared memory mapping name".to_string(),
            ));
        }

        let user_sid = current_process_user_sid()?;
        let sddl = build_user_system_sddl(&user_sid)?;
        let sd_guard = security_descriptor_from_sddl(&sddl)?;
        let sa = SecurityAttributes {
            n_length: core::mem::size_of::<SecurityAttributes>() as u32,
            lp_security_descriptor: sd_guard.0,
            b_inherit_handle: 0,
        };

        let wide_name: Vec<u16> = name.encode_utf16().chain(core::iter::once(0)).collect();
        let len = core::mem::size_of::<ShmArenaLayout>();
        let high = (len as u64 >> 32) as u32;
        let low = len as u32;

        // SAFETY: `wide_name` is NUL-terminated UTF-16, `sa` points to a live security descriptor
        // for the duration of `CreateFileMappingW`, and `len` matches `ShmArenaLayout`.
        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                &sa,
                PAGE_READWRITE,
                high,
                low,
                wide_name.as_ptr(),
            );
            drop(sd_guard);
            if handle.is_null() {
                return Err(AudioBackendError::IpcError(format!(
                    "CreateFileMappingW({name}) failed: {}",
                    std::io::Error::last_os_error()
                )));
            }
            let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let mapped = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, len);
            if mapped.is_null() {
                let err = std::io::Error::last_os_error();
                CloseHandle(handle);
                return Err(AudioBackendError::IpcError(format!(
                    "MapViewOfFile({name}) failed: {err}"
                )));
            }

            let ptr = mapped.cast::<ShmArenaLayout>();
            let layout = &mut *ptr;
            if !already_exists
                || layout.header.magic != SHM_ARENA_MAGIC
                || layout.header.protocol_version != SHM_PROTOCOL_VERSION
            {
                layout.header.magic = SHM_ARENA_MAGIC;
                layout.header.protocol_version = SHM_PROTOCOL_VERSION;
                layout.header.max_input_slots = SHM_ARENA_INPUT_SLOTS as u16;
                layout.header.max_output_slots = SHM_ARENA_OUTPUT_SLOTS as u16;
                layout
                    .header
                    .engine_pid
                    .store(std::process::id(), Ordering::Release);
                layout.header.peer_alive.store(true, Ordering::Release);
                layout.header.reserved = [0; 3];
                for slot in &mut layout.slots {
                    slot.init();
                }
                for name_slot in &mut layout.device_names {
                    name_slot.init();
                }
            }

            Ok(Self { handle, ptr, sddl })
        }
    }

    fn layout(&self) -> &ShmArenaLayout {
        // SAFETY: `self.ptr` is a valid, aligned mapping of `ShmArenaLayout`.
        unsafe { &*self.ptr }
    }
}

impl Drop for Win32ShmMapping {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` and `self.handle` came from successful `MapViewOfFile` and `CreateFileMappingW`.
        unsafe {
            if !self.ptr.is_null() {
                UnmapViewOfFile(self.ptr.cast::<c_void>());
            }
            if !self.handle.is_null() {
                CloseHandle(self.handle);
            }
        }
    }
}

/// Shares a [`Win32ShmMapping`] behind `Arc` so `io.rs` `VirtualShmIo` and IOCTL attachment
/// reference the same kernel section handle and mapped arena.
pub struct WindowsShmArena {
    mapping: Win32ShmMapping,
}

impl WindowsShmArena {
    /// Returns the underlying Win32 section `HANDLE`.
    #[must_use]
    pub fn raw_handle(&self) -> *mut c_void {
        self.mapping.handle
    }

    /// Returns the SDDL string applied when this mapping was created.
    #[must_use]
    pub fn sddl(&self) -> &str {
        &self.mapping.sddl
    }

    /// Returns the shared memory arena header.
    #[must_use]
    pub fn header(&self) -> &ShmArenaHeader {
        &self.mapping.layout().header
    }

    /// Returns a shared reference to slot `index` (`0..SHM_ARENA_TOTAL_SLOTS`), if in range.
    #[must_use]
    pub fn slot(&self, index: usize) -> Option<&ShmSlotRegion> {
        self.mapping.layout().slots.get(index)
    }

    /// Updates `present`, `enabled`, and `name` for `index` using odd/even generation fencing.
    ///
    /// Callers must serialize concurrent metadata writers.
    pub fn write_device_meta(&self, index: usize, present: bool, enabled: bool, name: &str) {
        if index >= SHM_ARENA_TOTAL_SLOTS {
            return;
        }
        let truncated = truncate_utf8_bytes(name, SHM_DEVICE_NAME_MAX_BYTES);
        let bytes = truncated.as_bytes();
        // SAFETY: `index < SHM_ARENA_TOTAL_SLOTS` and `self.mapping.ptr` is valid for `ShmArenaLayout`.
        // Atomic fields are accessed via shared references; `name_utf8` is written under odd/even
        // `generation` fencing without forming `&mut` over the entire slot.
        unsafe {
            let slot_ptr = core::ptr::addr_of_mut!((*self.mapping.ptr).device_names[index]);
            let generation = &*core::ptr::addr_of!((*slot_ptr).generation);
            let present_atom = &*core::ptr::addr_of!((*slot_ptr).present);
            let enabled_atom = &*core::ptr::addr_of!((*slot_ptr).enabled);
            let name_len = &*core::ptr::addr_of!((*slot_ptr).name_len);
            let utf8_ptr = core::ptr::addr_of_mut!((*slot_ptr).name_utf8).cast::<u8>();

            let prev = generation.load(Ordering::Relaxed);
            let writing_gen = (prev & !1).wrapping_add(1);
            generation.store(writing_gen, Ordering::Release);
            fence(Ordering::Release);

            present_atom.store(present, Ordering::Release);
            enabled_atom.store(enabled, Ordering::Release);
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), utf8_ptr, bytes.len());
            if bytes.len() < SHM_DEVICE_NAME_MAX_BYTES {
                core::ptr::write_bytes(
                    utf8_ptr.add(bytes.len()),
                    0,
                    SHM_DEVICE_NAME_MAX_BYTES - bytes.len(),
                );
            }
            name_len.store(bytes.len() as u32, Ordering::Release);

            fence(Ordering::Release);
            generation.store(writing_gen.wrapping_add(1), Ordering::Release);
        }
    }
}

fn build_sync_request(
    slot_index: usize,
    spec: &VirtualDeviceSpec,
    safe_name: &str,
) -> VoxidDeviceSyncRequest {
    let mut name_utf8 = [0u8; SHM_DEVICE_NAME_MAX_BYTES];
    let bytes = safe_name.as_bytes();
    let copy_len = bytes.len().min(SHM_DEVICE_NAME_MAX_BYTES);
    name_utf8[..copy_len].copy_from_slice(&bytes[..copy_len]);
    VoxidDeviceSyncRequest {
        slot_index: slot_index as u32,
        device_id: spec.id.0,
        direction: match spec.direction {
            DeviceDirection::Input => 0,
            DeviceDirection::Output => 1,
        },
        enabled: u8::from(spec.enabled),
        reserved: [0; 2],
        name_len: copy_len as u32,
        name_utf8,
    }
}

fn try_attach_bridge(
    arena: &WindowsShmArena,
    bridge: &mut dyn WindowsDriverBridge,
) -> Result<(), String> {
    let version = bridge
        .probe_version()
        .map_err(|err| format!("Windows virtual audio driver unavailable ({err})"))?;
    if version.protocol_version != SHM_PROTOCOL_VERSION {
        return Err(format!(
            "Windows virtual audio driver protocol version {} mismatches engine {}; running in degraded in-memory mode",
            version.protocol_version, SHM_PROTOCOL_VERSION
        ));
    }
    let req = VoxidShmAttachRequest {
        magic: SHM_ARENA_MAGIC,
        protocol_version: SHM_PROTOCOL_VERSION,
        layout_size: core::mem::size_of::<ShmArenaLayout>() as u64,
        shm_handle: arena.raw_handle() as usize as u64,
        engine_pid: std::process::id(),
        reserved: 0,
    };
    bridge
        .attach_shm(&req)
        .map_err(|err| format!("IOCTL_VOXID_ATTACH_SHM failed ({err})"))
}

/// Windows virtual audio device backend over [`MemoryAudioBackend`], SID-restricted named
/// shared memory, and an optional [`WindowsDriverBridge`].
pub struct WindowsVirtualAudioBackend {
    inner: MemoryAudioBackend,
    driver_attached: bool,
    mapping_name: String,
    slots: [Option<(DeviceDirection, DeviceId)>; SHM_ARENA_TOTAL_SLOTS],
    shm: Option<Arc<WindowsShmArena>>,
    bridge: Option<Box<dyn WindowsDriverBridge>>,
}

impl WindowsVirtualAudioBackend {
    /// Opens the default Windows virtual audio backend (`Local\voxid-shm-v1`).
    ///
    /// When the Windows virtual audio driver is not installed or shared memory
    /// creation fails, degrades gracefully to in-memory slot management and
    /// returns a non-fatal warning message.
    #[must_use]
    pub fn open_default() -> (Self, Option<String>) {
        match Win32ShmMapping::create_or_open(DEFAULT_WINDOWS_SHM_NAME) {
            Ok(mapping) => (
                Self {
                    inner: MemoryAudioBackend::new(),
                    driver_attached: false,
                    mapping_name: DEFAULT_WINDOWS_SHM_NAME.to_string(),
                    slots: [None; SHM_ARENA_TOTAL_SLOTS],
                    shm: Some(Arc::new(WindowsShmArena { mapping })),
                    bridge: None,
                },
                Some(
                    "Windows virtual audio driver is not installed; running in degraded in-memory mode"
                        .to_string(),
                ),
            ),
            Err(err) => (
                Self {
                    inner: MemoryAudioBackend::new(),
                    driver_attached: false,
                    mapping_name: DEFAULT_WINDOWS_SHM_NAME.to_string(),
                    slots: [None; SHM_ARENA_TOTAL_SLOTS],
                    shm: None,
                    bridge: None,
                },
                Some(format!(
                    "Windows shared memory unavailable ({err}); running in degraded in-memory mode"
                )),
            ),
        }
    }

    /// Opens the default Windows virtual audio backend and attempts to attach `bridge`.
    #[must_use]
    pub fn open_default_with_bridge(
        mut bridge: Box<dyn WindowsDriverBridge>,
    ) -> (Self, Option<String>) {
        match Win32ShmMapping::create_or_open(DEFAULT_WINDOWS_SHM_NAME) {
            Ok(mapping) => {
                let arena = Arc::new(WindowsShmArena { mapping });
                let (driver_attached, warning) = match try_attach_bridge(&arena, bridge.as_mut()) {
                    Ok(()) => (true, None),
                    Err(msg) => (false, Some(msg)),
                };
                (
                    Self {
                        inner: MemoryAudioBackend::new(),
                        driver_attached,
                        mapping_name: DEFAULT_WINDOWS_SHM_NAME.to_string(),
                        slots: [None; SHM_ARENA_TOTAL_SLOTS],
                        shm: Some(arena),
                        bridge: Some(bridge),
                    },
                    warning,
                )
            }
            Err(err) => (
                Self {
                    inner: MemoryAudioBackend::new(),
                    driver_attached: false,
                    mapping_name: DEFAULT_WINDOWS_SHM_NAME.to_string(),
                    slots: [None; SHM_ARENA_TOTAL_SLOTS],
                    shm: None,
                    bridge: Some(bridge),
                },
                Some(format!(
                    "Windows shared memory unavailable ({err}); running in degraded in-memory mode"
                )),
            ),
        }
    }

    /// Creates a `WindowsVirtualAudioBackend` backed by a specific Win32 named
    /// shared memory mapping (primarily for isolated tests).
    pub fn with_mapping_name(name: impl Into<String>) -> Result<Self, AudioBackendError> {
        let mapping_name = name.into();
        let mapping = Win32ShmMapping::create_or_open(&mapping_name)?;
        Ok(Self {
            inner: MemoryAudioBackend::new(),
            driver_attached: true,
            mapping_name,
            slots: [None; SHM_ARENA_TOTAL_SLOTS],
            shm: Some(Arc::new(WindowsShmArena { mapping })),
            bridge: None,
        })
    }

    /// Creates a `WindowsVirtualAudioBackend` backed by `name` and attaches `bridge` only when
    /// the driver reports `SHM_PROTOCOL_VERSION` and `IOCTL_VOXID_ATTACH_SHM` succeeds.
    pub fn with_mapping_name_and_bridge(
        name: impl Into<String>,
        mut bridge: Box<dyn WindowsDriverBridge>,
    ) -> Result<Self, AudioBackendError> {
        let mapping_name = name.into();
        let mapping = Win32ShmMapping::create_or_open(&mapping_name)?;
        let arena = Arc::new(WindowsShmArena { mapping });
        let driver_attached = try_attach_bridge(&arena, bridge.as_mut()).is_ok();
        Ok(Self {
            inner: MemoryAudioBackend::new(),
            driver_attached,
            mapping_name,
            slots: [None; SHM_ARENA_TOTAL_SLOTS],
            shm: Some(arena),
            bridge: Some(bridge),
        })
    }

    /// Returns whether the Windows virtual audio driver is attached.
    #[must_use]
    pub const fn is_driver_attached(&self) -> bool {
        self.driver_attached
    }

    /// Returns the Win32 named shared memory mapping name.
    #[must_use]
    pub fn mapping_name(&self) -> &str {
        &self.mapping_name
    }

    /// Returns a cloned handle to the shared Win32 memory arena, if mapped.
    #[must_use]
    pub fn shared_arena(&self) -> Option<Arc<WindowsShmArena>> {
        self.shm.as_ref().map(Arc::clone)
    }

    /// Explicitly detaches the driver bridge (`IOCTL_VOXID_DETACH_SHM`) and marks
    /// the backend detached so subsequent audio blocks output silence.
    pub fn detach_driver(&mut self) -> Result<(), AudioBackendError> {
        let res = if let Some(bridge) = self.bridge.as_mut() {
            bridge.detach_shm()
        } else {
            Ok(())
        };
        self.driver_attached = false;
        if let Some(arena) = self.shm.as_ref() {
            arena.header().peer_alive.store(false, Ordering::Release);
        }
        res
    }

    /// Reads `(generation, peer_alive, active, name)` from the shared memory slot
    /// for `(direction, id)`, if mapped and populated.
    #[must_use]
    pub fn read_slot_snapshot(
        &self,
        direction: DeviceDirection,
        id: DeviceId,
    ) -> Option<(u64, bool, bool, String)> {
        let idx = self
            .slot_index_for_id(id)
            .or_else(|| shm_slot_index(direction, id))?;
        let shm = self.shm.as_ref()?;
        let layout = shm.mapping.layout();
        let peer_alive = layout.slots[idx].header.peer_alive.load(Ordering::Acquire);
        let active = layout.slots[idx].header.active.load(Ordering::Acquire);
        let (generation, name) = layout.device_names[idx].read_name()?;
        Some((generation, peer_alive, active, name))
    }

    /// Processes one real-time audio block without heap allocation, deallocation,
    /// locking, or blocking I/O.
    ///
    /// Outputs silence (`0.0_f32`) when detached, when shared memory is unavailable,
    /// when `ShmArenaHeader` magic/version/`peer_alive` fails, or when any active
    /// bound slot has an invalid `SharedRingHeader` or `peer_alive == false`.
    pub fn process_audio_block(&self, slice: &mut RealtimeAudioSlice<'_>) {
        if !self.is_audio_path_healthy(slice.direction, slice.id) {
            slice.samples.fill(0.0_f32);
            return;
        }
        self.inner.process_realtime_slice(slice);
    }

    fn is_audio_path_healthy(&self, direction: DeviceDirection, id: DeviceId) -> bool {
        if !self.driver_attached {
            return false;
        }
        let Some(arena) = self.shm.as_ref() else {
            return false;
        };
        let layout = arena.mapping.layout();
        if layout.header.magic != SHM_ARENA_MAGIC
            || layout.header.protocol_version != SHM_PROTOCOL_VERSION
            || !layout.header.peer_alive.load(Ordering::Acquire)
        {
            return false;
        }
        if let Some(idx) = self
            .slot_index_for_id(id)
            .or_else(|| shm_slot_index(direction, id))
            && self.slots[idx] == Some((direction, id))
        {
            let hdr = &layout.slots[idx].header;
            if hdr.magic != SHARED_RING_MAGIC
                || hdr.version != SHARED_RING_VERSION
                || !hdr.peer_alive.load(Ordering::Acquire)
            {
                return false;
            }
        }
        true
    }

    fn allocate_slot_index(&self, direction: DeviceDirection, id: DeviceId) -> Option<usize> {
        if let Some(idx) = shm_slot_index(direction, id)
            && self.slots[idx].is_none()
        {
            return Some(idx);
        }
        let range = match direction {
            DeviceDirection::Input => 0..SHM_ARENA_INPUT_SLOTS,
            DeviceDirection::Output => SHM_ARENA_INPUT_SLOTS..SHM_ARENA_TOTAL_SLOTS,
        };
        self.slots[range.clone()]
            .iter()
            .position(Option::is_none)
            .map(|offset| range.start + offset)
    }

    fn slot_index_for_id(&self, id: DeviceId) -> Option<usize> {
        self.slots
            .iter()
            .position(|entry| matches!(entry, Some((_, dev_id)) if *dev_id == id))
    }
}

impl Drop for WindowsVirtualAudioBackend {
    fn drop(&mut self) {
        if self.driver_attached
            && let Some(bridge) = self.bridge.as_mut()
        {
            let _ = bridge.detach_shm();
        }
    }
}

impl AudioBackend for WindowsVirtualAudioBackend {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
        let id = spec.id;
        let direction = spec.direction;
        let enabled = spec.enabled;
        let safe_name =
            truncate_utf8_bytes(spec.name.trim(), SHM_DEVICE_NAME_MAX_BYTES).to_string();
        let slot_idx = self.allocate_slot_index(direction, id);

        self.inner.add_device(spec.clone())?;

        if self.driver_attached
            && let Some(idx) = slot_idx
            && let Some(bridge) = self.bridge.as_mut()
        {
            let req = build_sync_request(idx, &spec, &safe_name);
            if let Err(err) = bridge.sync_device(&req) {
                let _ = self.inner.remove_device(id);
                return Err(err);
            }
        }

        if let Some(idx) = slot_idx {
            self.slots[idx] = Some((direction, id));
            if let Some(shm) = self.shm.as_ref() {
                let layout = shm.mapping.layout();
                layout.slots[idx]
                    .header
                    .peer_alive
                    .store(true, Ordering::Release);
                layout.slots[idx]
                    .header
                    .active
                    .store(enabled, Ordering::Release);
                shm.write_device_meta(idx, true, enabled, &safe_name);
            }
        }
        Ok(())
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        let slot_idx = self.slot_index_for_id(id);
        let prev_spec = self.inner.list_devices().into_iter().find(|d| d.id == id);
        if prev_spec.is_none() {
            return self.inner.remove_device(id);
        }

        if self.driver_attached
            && let Some(idx) = slot_idx
            && let Some(bridge) = self.bridge.as_mut()
        {
            let req = VoxidDeviceRemoveRequest {
                slot_index: idx as u32,
                device_id: id.0,
            };
            bridge.remove_device(&req)?;
        }

        self.inner.remove_device(id)?;
        if let Some(idx) = slot_idx {
            self.slots[idx] = None;
            if let Some(shm) = self.shm.as_ref() {
                let layout = shm.mapping.layout();
                layout.slots[idx]
                    .header
                    .active
                    .store(false, Ordering::Release);
                layout.slots[idx]
                    .header
                    .peer_alive
                    .store(false, Ordering::Release);
                shm.write_device_meta(idx, false, false, "");
            }
        }
        Ok(())
    }

    fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError> {
        let slot_idx = self.slot_index_for_id(id);
        let existing = self.inner.list_devices().into_iter().find(|d| d.id == id);
        let Some(mut spec) = existing else {
            return self.inner.rename_device(id, new_name);
        };
        let safe_name = truncate_utf8_bytes(new_name.trim(), SHM_DEVICE_NAME_MAX_BYTES).to_string();
        if safe_name.is_empty() {
            return self.inner.rename_device(id, new_name);
        }

        if self.driver_attached
            && let Some(idx) = slot_idx
            && let Some(bridge) = self.bridge.as_mut()
        {
            spec.name.clone_from(&safe_name);
            let req = build_sync_request(idx, &spec, &safe_name);
            bridge.sync_device(&req)?;
        }

        self.inner.rename_device(id, new_name)?;
        if let Some(idx) = slot_idx
            && let Some(shm) = self.shm.as_ref()
        {
            shm.write_device_meta(idx, true, spec.enabled, &safe_name);
        }
        Ok(())
    }

    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError> {
        let slot_idx = self.slot_index_for_id(id);
        let existing = self.inner.list_devices().into_iter().find(|d| d.id == id);
        let Some(spec) = existing else {
            return self.inner.set_device_enabled(id, enabled);
        };

        if self.driver_attached
            && let Some(idx) = slot_idx
            && let Some(bridge) = self.bridge.as_mut()
        {
            let req = VoxidDeviceEnabledRequest {
                slot_index: idx as u32,
                device_id: id.0,
                enabled: u8::from(enabled),
                reserved: [0; 3],
            };
            bridge.set_device_enabled(&req)?;
        }

        self.inner.set_device_enabled(id, enabled)?;
        if let Some(idx) = slot_idx
            && let Some(shm) = self.shm.as_ref()
        {
            shm.mapping.layout().slots[idx]
                .header
                .active
                .store(enabled, Ordering::Release);
            let safe_name =
                truncate_utf8_bytes(spec.name.trim(), SHM_DEVICE_NAME_MAX_BYTES).to_string();
            shm.write_device_meta(idx, true, enabled, &safe_name);
        }
        Ok(())
    }

    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
        self.inner.device_state(id)
    }

    fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
        self.inner.list_devices()
    }
}
