//! Hand-declared Win32 bindings and helpers shared by the Windows virtual audio
//! backend (`backend::windows`), the named-pipe IPC transport
//! (`engine::ipc::transport::windows`), and the Windows telemetry mapping
//! (`engine::telemetry_shm`) (root ADR 0226 section 4).
//!
//! The crate keeps no Windows dependency (`windows-sys` is not in its tree), so
//! every function is declared with `extern "system"` like the shared-memory code
//! that predates this module.

#![allow(non_snake_case, clippy::upper_case_acronyms)]
// The pipe and telemetry bindings are only used with the `ipc` feature.
#![cfg_attr(not(feature = "ipc"), allow(dead_code))]

use core::ffi::c_void;
use std::io;

pub(crate) type HANDLE = *mut c_void;

pub(crate) const INVALID_HANDLE_VALUE: HANDLE = (-1isize) as HANDLE;
pub(crate) const PAGE_READONLY: u32 = 0x02;
pub(crate) const PAGE_READWRITE: u32 = 0x04;
pub(crate) const FILE_MAP_ALL_ACCESS: u32 = 0x000F_001F;
pub(crate) const FILE_MAP_READ: u32 = 0x0004;
pub(crate) const ERROR_FILE_NOT_FOUND: u32 = 2;
pub(crate) const ERROR_ACCESS_DENIED: u32 = 5;
pub(crate) const ERROR_BROKEN_PIPE: u32 = 109;
pub(crate) const ERROR_ALREADY_EXISTS: u32 = 183;
pub(crate) const ERROR_PIPE_BUSY: u32 = 231;
pub(crate) const ERROR_NO_DATA: u32 = 232;
pub(crate) const ERROR_PIPE_NOT_CONNECTED: u32 = 233;
pub(crate) const ERROR_PIPE_CONNECTED: u32 = 535;
pub(crate) const ERROR_OPERATION_ABORTED: u32 = 995;
pub(crate) const ERROR_IO_PENDING: u32 = 997;
pub(crate) const TOKEN_QUERY: u32 = 0x0008;
pub(crate) const TOKEN_USER_INFO_CLASS: u32 = 1;
pub(crate) const SDDL_REVISION_1: u32 = 1;
pub(crate) const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
#[cfg(feature = "ipc")]
pub(crate) const PROCESS_TERMINATE: u32 = 0x0001;
pub(crate) const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
pub(crate) const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
pub(crate) const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
pub(crate) const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
pub(crate) const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
pub(crate) const PIPE_WAIT: u32 = 0x0000_0000;
pub(crate) const PIPE_REJECT_REMOTE_CLIENTS: u32 = 0x0000_0008;
pub(crate) const PIPE_UNLIMITED_INSTANCES: u32 = 255;
pub(crate) const GENERIC_READ: u32 = 0x8000_0000;
pub(crate) const GENERIC_WRITE: u32 = 0x4000_0000;
pub(crate) const OPEN_EXISTING: u32 = 3;
pub(crate) const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
pub(crate) const SECURITY_IDENTIFICATION: u32 = 1 << 16;
pub(crate) const WAIT_OBJECT_0: u32 = 0;
pub(crate) const WAIT_TIMEOUT: u32 = 0x0000_0102;
pub(crate) const INFINITE: u32 = 0xFFFF_FFFF;

#[repr(C)]
pub(crate) struct SecurityAttributes {
    pub(crate) n_length: u32,
    pub(crate) lp_security_descriptor: *mut c_void,
    pub(crate) b_inherit_handle: i32,
}

#[repr(C)]
pub(crate) struct SidAndAttributes {
    pub(crate) sid: *mut c_void,
    pub(crate) attributes: u32,
}

/// Win32 `OVERLAPPED` (the `Offset`/`OffsetHigh` pair overlaps `Pointer`).
#[repr(C)]
pub(crate) struct Overlapped {
    pub(crate) internal: usize,
    pub(crate) internal_high: usize,
    pub(crate) offset: u32,
    pub(crate) offset_high: u32,
    pub(crate) h_event: HANDLE,
}

impl Overlapped {
    pub(crate) fn with_event(event: HANDLE) -> Self {
        Self {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: 0,
            h_event: event,
        }
    }
}

/// Win32 `FILETIME`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileTime {
    low: u32,
    high: u32,
}

/// Win32 `BY_HANDLE_FILE_INFORMATION`; each `FILETIME` is two `u32`.
#[repr(C)]
#[derive(Default)]
struct ByHandleFileInformation {
    file_attributes: u32,
    creation_time: [u32; 2],
    last_access_time: [u32; 2],
    last_write_time: [u32; 2],
    volume_serial_number: u32,
    file_size_high: u32,
    file_size_low: u32,
    number_of_links: u32,
    file_index_high: u32,
    file_index_low: u32,
}

/// Volume serial number and file index, which identify an open file.
pub(crate) fn file_identity(file: &std::fs::File) -> io::Result<(u32, u32, u32)> {
    use std::os::windows::io::AsRawHandle;

    let mut info = ByHandleFileInformation::default();
    // SAFETY: the handle is open for the lifetime of `file`, and `info` is a live local.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &raw mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.volume_serial_number,
        info.file_index_high,
        info.file_index_low,
    ))
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn CreateFileMappingW(
        hFile: HANDLE,
        lpFileMappingAttributes: *const SecurityAttributes,
        flProtect: u32,
        dwMaximumSizeHigh: u32,
        dwMaximumSizeLow: u32,
        lpName: *const u16,
    ) -> HANDLE;
    pub(crate) fn OpenFileMappingW(
        dwDesiredAccess: u32,
        bInheritHandle: i32,
        lpName: *const u16,
    ) -> HANDLE;
    pub(crate) fn MapViewOfFile(
        hFileMappingObject: HANDLE,
        dwDesiredAccess: u32,
        dwFileOffsetHigh: u32,
        dwFileOffsetLow: u32,
        dwNumberOfBytesToMap: usize,
    ) -> *mut c_void;
    pub(crate) fn UnmapViewOfFile(lpBaseAddress: *const c_void) -> i32;
    pub(crate) fn CloseHandle(hObject: HANDLE) -> i32;
    pub(crate) fn GetLastError() -> u32;
    fn GetFileInformationByHandle(
        hFile: HANDLE,
        lpFileInformation: *mut ByHandleFileInformation,
    ) -> i32;
    pub(crate) fn GetCurrentProcess() -> HANDLE;
    fn GetProcessTimes(
        hProcess: HANDLE,
        lpCreationTime: *mut FileTime,
        lpExitTime: *mut FileTime,
        lpKernelTime: *mut FileTime,
        lpUserTime: *mut FileTime,
    ) -> i32;
    fn GetExitCodeProcess(hProcess: HANDLE, lpExitCode: *mut u32) -> i32;
    fn TerminateProcess(hProcess: HANDLE, uExitCode: u32) -> i32;
    fn QueryFullProcessImageNameW(
        hProcess: HANDLE,
        dwFlags: u32,
        lpExeName: *mut u16,
        lpdwSize: *mut u32,
    ) -> i32;
    pub(crate) fn LocalFree(hMem: *mut c_void) -> *mut c_void;
    pub(crate) fn OpenProcess(
        dwDesiredAccess: u32,
        bInheritHandle: i32,
        dwProcessId: u32,
    ) -> HANDLE;
    pub(crate) fn CreateNamedPipeW(
        lpName: *const u16,
        dwOpenMode: u32,
        dwPipeMode: u32,
        nMaxInstances: u32,
        nOutBufferSize: u32,
        nInBufferSize: u32,
        nDefaultTimeOut: u32,
        lpSecurityAttributes: *const SecurityAttributes,
    ) -> HANDLE;
    pub(crate) fn ConnectNamedPipe(hNamedPipe: HANDLE, lpOverlapped: *mut Overlapped) -> i32;
    pub(crate) fn DisconnectNamedPipe(hNamedPipe: HANDLE) -> i32;
    pub(crate) fn WaitNamedPipeW(lpNamedPipeName: *const u16, nTimeOut: u32) -> i32;
    pub(crate) fn GetNamedPipeClientProcessId(Pipe: HANDLE, ClientProcessId: *mut u32) -> i32;
    pub(crate) fn CreateFileW(
        lpFileName: *const u16,
        dwDesiredAccess: u32,
        dwShareMode: u32,
        lpSecurityAttributes: *const SecurityAttributes,
        dwCreationDisposition: u32,
        dwFlagsAndAttributes: u32,
        hTemplateFile: HANDLE,
    ) -> HANDLE;
    pub(crate) fn ReadFile(
        hFile: HANDLE,
        lpBuffer: *mut c_void,
        nNumberOfBytesToRead: u32,
        lpNumberOfBytesRead: *mut u32,
        lpOverlapped: *mut Overlapped,
    ) -> i32;
    pub(crate) fn WriteFile(
        hFile: HANDLE,
        lpBuffer: *const c_void,
        nNumberOfBytesToWrite: u32,
        lpNumberOfBytesWritten: *mut u32,
        lpOverlapped: *mut Overlapped,
    ) -> i32;
    pub(crate) fn GetOverlappedResult(
        hFile: HANDLE,
        lpOverlapped: *mut Overlapped,
        lpNumberOfBytesTransferred: *mut u32,
        bWait: i32,
    ) -> i32;
    pub(crate) fn CancelIoEx(hFile: HANDLE, lpOverlapped: *mut Overlapped) -> i32;
    pub(crate) fn CreateEventW(
        lpEventAttributes: *const SecurityAttributes,
        bManualReset: i32,
        bInitialState: i32,
        lpName: *const u16,
    ) -> HANDLE;
    pub(crate) fn SetEvent(hEvent: HANDLE) -> i32;
    pub(crate) fn WaitForSingleObject(hHandle: HANDLE, dwMilliseconds: u32) -> u32;
    pub(crate) fn WaitForMultipleObjects(
        nCount: u32,
        lpHandles: *const HANDLE,
        bWaitAll: i32,
        dwMilliseconds: u32,
    ) -> u32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    pub(crate) fn OpenProcessToken(
        process_handle: HANDLE,
        desired_access: u32,
        token_handle: *mut HANDLE,
    ) -> i32;
    pub(crate) fn GetTokenInformation(
        token_handle: HANDLE,
        token_information_class: u32,
        token_information: *mut c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
    pub(crate) fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> i32;
    pub(crate) fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        string_security_descriptor: *const u16,
        string_sd_revision: u32,
        security_descriptor: *mut *mut c_void,
        security_descriptor_size: *mut u32,
    ) -> i32;
}

/// Frees a `LocalAlloc`-owned pointer on drop.
pub(crate) struct LocalAllocGuard(pub(crate) *mut c_void);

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

/// Closes an owned kernel handle on drop.
pub(crate) struct HandleGuard(pub(crate) HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is an owned Win32 kernel handle.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

// SAFETY: Kernel handles may be used and closed from any thread.
unsafe impl Send for HandleGuard {}
// SAFETY: Win32 handle operations used through shared references are thread-safe.
unsafe impl Sync for HandleGuard {}

/// Encodes `s` as NUL-terminated UTF-16.
#[must_use]
pub(crate) fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// Returns the string SID (`S-1-5-...`) of the user owning `process`.
pub(crate) fn process_user_sid(process: HANDLE) -> io::Result<String> {
    // SAFETY: Out-pointers are valid; the token handle and SID string are
    // released through guards; buffers are sized from the probe call.
    unsafe {
        let mut token: HANDLE = core::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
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
            return Err(io::Error::last_os_error());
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
            return Err(io::Error::last_os_error());
        }

        let token_user = &*(buf.as_ptr().cast::<SidAndAttributes>());
        let mut sid_str_ptr: *mut u16 = core::ptr::null_mut();
        if ConvertSidToStringSidW(token_user.sid, &mut sid_str_ptr) == 0 || sid_str_ptr.is_null() {
            return Err(io::Error::last_os_error());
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

/// Returns the string SID of the user running the current process.
pub(crate) fn current_process_user_sid() -> io::Result<String> {
    // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no closing.
    process_user_sid(unsafe { GetCurrentProcess() })
}

/// Opens process `pid` for queries, and for `access` too.
pub(crate) fn open_process(pid: u32, access: u32) -> io::Result<HandleGuard> {
    // SAFETY: `OpenProcess` has no pointer arguments; the handle is closed by the guard.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | access, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(HandleGuard(process))
}

/// When `process` was created, in units of 100 ns.
#[cfg(feature = "ipc")]
pub(crate) fn creation_time(process: &HandleGuard) -> io::Result<u64> {
    let mut times = [FileTime::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: The handle is live, and each pointer refers to a live `FILETIME`.
    if unsafe { GetProcessTimes(process.0, created, exited, kernel, user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from(times[0].high) << 32 | u64::from(times[0].low))
}

/// Whether `process` has ended. An open handle keeps its PID in use until then and longer.
#[cfg(feature = "ipc")]
pub(crate) fn has_exited(process: &HandleGuard) -> io::Result<bool> {
    const STILL_ACTIVE: u32 = 259;
    let mut code = 0;
    // SAFETY: The handle is live, and `code` is a live local.
    if unsafe { GetExitCodeProcess(process.0, &raw mut code) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(code != STILL_ACTIVE)
}

/// Path of the executable of `process`.
#[cfg(feature = "ipc")]
pub(crate) fn image_path(process: &HandleGuard) -> io::Result<String> {
    // The longest path that Windows allows.
    let mut path = vec![0_u16; 32_768];
    let mut len = path.len() as u32;
    // SAFETY: The handle is live, and `path` is writable for `len` characters.
    if unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &raw mut len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(String::from_utf16_lossy(&path[..len as usize]))
}

/// Ends `process`, which was opened with [`PROCESS_TERMINATE`].
#[cfg(feature = "ipc")]
pub(crate) fn terminate(process: &HandleGuard) -> io::Result<()> {
    // SAFETY: The handle is live.
    if unsafe { TerminateProcess(process.0, 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Returns the string SID of the user owning process `pid`.
pub(crate) fn pid_user_sid(pid: u32) -> io::Result<String> {
    process_user_sid(open_process(pid, 0)?.0)
}

/// Converts an SDDL string into a self-relative security descriptor.
pub(crate) fn security_descriptor_from_sddl(sddl: &str) -> io::Result<LocalAllocGuard> {
    let wide_sddl = to_wide(sddl);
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
        return Err(io::Error::last_os_error());
    }
    Ok(LocalAllocGuard(sd))
}

/// Returns `true` when `sid` has the textual form `S-1-<authority>-<sub>...`.
#[must_use]
pub(crate) fn is_valid_windows_sid(sid: &str) -> bool {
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

/// Builds a protected DACL SDDL that grants full access only to `user_sid`
/// (`D:P(A;;GA;;;<SID>)`), used by the engine pipe and telemetry mapping.
pub fn build_user_only_sddl(user_sid: &str) -> Result<String, String> {
    if !is_valid_windows_sid(user_sid) {
        return Err(format!("invalid Windows user SID `{user_sid}`"));
    }
    Ok(format!("D:P(A;;GA;;;{user_sid})"))
}

/// Owned security attributes whose descriptor stays alive with the value.
pub(crate) struct OwnedSecurityAttributes {
    _sd: LocalAllocGuard,
    sa: SecurityAttributes,
}

impl OwnedSecurityAttributes {
    pub(crate) fn from_sddl(sddl: &str) -> io::Result<Self> {
        let sd = security_descriptor_from_sddl(sddl)?;
        let sa = SecurityAttributes {
            n_length: core::mem::size_of::<SecurityAttributes>() as u32,
            lp_security_descriptor: sd.0,
            b_inherit_handle: 0,
        };
        Ok(Self { _sd: sd, sa })
    }

    /// Security attributes allowing only the current user (`D:P(A;;GA;;;<SID>)`).
    pub(crate) fn current_user_only() -> io::Result<Self> {
        let sid = current_process_user_sid()?;
        let sddl = build_user_only_sddl(&sid).map_err(io::Error::other)?;
        Self::from_sddl(&sddl)
    }

    pub(crate) fn as_ptr(&self) -> *const SecurityAttributes {
        &self.sa
    }
}

// SAFETY: The descriptor is owned, never mutated after creation, and freed once.
unsafe impl Send for OwnedSecurityAttributes {}
