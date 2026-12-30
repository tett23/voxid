//! AudioWorkgroup and real-time thread scheduling abstraction
//! (docs/adr/0024-audio-workgroup-and-rt-scheduling.md).
//!
//! Provides a platform-independent [`AudioWorkgroup`] trait, an RAII
//! [`RtWorkgroupGuard`] guaranteeing symmetric join/leave and safe fallback
//! to [`RtScheduleMode::Standard`], [`NoopAudioWorkgroup`] for WASM/headless
//! targets, and [`MockAudioWorkgroup`] for deterministic unit testing.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

/// Final real-time scheduling mode applied to the audio thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RtScheduleMode {
    /// Joined macOS CoreAudio `AudioWorkgroup` (`os_workgroup_join`).
    WorkgroupJoined,
    /// Applied macOS Mach `THREAD_TIME_CONSTRAINT_POLICY`.
    TimeConstraint,
    /// Applied Windows MMCSS, Linux `RTKit`, or `SCHED_FIFO` real-time priority.
    RtPriority,
    /// Standard priority fallback (permission denied, unsupported, or test).
    #[default]
    Standard,
}

impl RtScheduleMode {
    /// Returns the `snake_case` identifier used in reports and JSON output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorkgroupJoined => "workgroup_joined",
            Self::TimeConstraint => "time_constraint",
            Self::RtPriority => "rt_priority",
            Self::Standard => "standard",
        }
    }
}

/// Recoverable error returned when joining or leaving a real-time scheduling domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RtScheduleError {
    UnsupportedPlatform,
    DeviceUnavailable,
    PermissionDenied,
    AlreadyJoined,
    OsError(i32),
}

impl fmt::Display for RtScheduleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform => write!(f, "unsupported_platform"),
            Self::DeviceUnavailable => write!(f, "device_unavailable"),
            Self::PermissionDenied => write!(f, "permission_denied"),
            Self::AlreadyJoined => write!(f, "already_joined"),
            Self::OsError(code) => write!(f, "os_error({code})"),
        }
    }
}

impl std::error::Error for RtScheduleError {}

/// Parameters for real-time scheduling setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtScheduleConfig {
    pub sample_rate_hz: u32,
    pub block_frames: u32,
    pub rt_priority: u8,
}

impl Default for RtScheduleConfig {
    fn default() -> Self {
        Self {
            sample_rate_hz: 48_000,
            block_frames: 128,
            rt_priority: 70,
        }
    }
}

/// Summary of a [`RtWorkgroupGuard::enter`] attempt and any fallback reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RtScheduleOutcome {
    pub mode: RtScheduleMode,
    pub fallback_reason: Option<RtScheduleError>,
}

/// Platform-independent abstraction for audio workgroup / RT priority domains.
pub trait AudioWorkgroup: Send {
    /// Joins the current thread to the workgroup or RT priority domain.
    fn join(&mut self, config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError>;
    /// Leaves the workgroup or RT priority domain.
    fn leave(&mut self) -> Result<(), RtScheduleError>;
    /// Returns whether the current thread is currently joined.
    fn is_joined(&self) -> bool;
    /// Returns a fallback reason when `join` succeeded with degraded scheduling.
    fn fallback_reason(&self) -> Option<RtScheduleError> {
        None
    }
}

/// RAII guard that enforces symmetric join/leave and safe fallback to [`RtScheduleMode::Standard`].
pub struct RtWorkgroupGuard<W: AudioWorkgroup> {
    workgroup: W,
    outcome: RtScheduleOutcome,
    active: bool,
}

impl<W: AudioWorkgroup> RtWorkgroupGuard<W> {
    /// Attempts to join `workgroup`; falls back to [`RtScheduleMode::Standard`] on error without panicking.
    #[must_use]
    pub fn enter(mut workgroup: W, config: &RtScheduleConfig) -> Self {
        match workgroup.join(config) {
            Ok(mode) => {
                let fallback_reason = workgroup.fallback_reason();
                Self {
                    workgroup,
                    outcome: RtScheduleOutcome {
                        mode,
                        fallback_reason,
                    },
                    active: true,
                }
            }
            Err(err) => Self {
                workgroup,
                outcome: RtScheduleOutcome {
                    mode: RtScheduleMode::Standard,
                    fallback_reason: Some(err),
                },
                active: false,
            },
        }
    }

    /// Returns the applied scheduling mode and any fallback reason.
    #[must_use]
    pub const fn outcome(&self) -> RtScheduleOutcome {
        self.outcome
    }

    /// Explicitly leaves the workgroup (prevents duplicate leave on `Drop`).
    pub fn leave(&mut self) -> Result<(), RtScheduleError> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        self.workgroup.leave()
    }
}

impl<W: AudioWorkgroup> Drop for RtWorkgroupGuard<W> {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            let _ = self.workgroup.leave();
        }
    }
}

/// No-op [`AudioWorkgroup`] for WASM and headless environments without OS RT APIs.
#[derive(Debug, Default)]
pub struct NoopAudioWorkgroup {
    joined: bool,
}

impl NoopAudioWorkgroup {
    /// Creates a new [`NoopAudioWorkgroup`].
    #[must_use]
    pub const fn new() -> Self {
        Self { joined: false }
    }
}

impl AudioWorkgroup for NoopAudioWorkgroup {
    fn join(&mut self, _config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError> {
        if self.joined {
            return Err(RtScheduleError::AlreadyJoined);
        }
        self.joined = true;
        Ok(RtScheduleMode::Standard)
    }

    fn leave(&mut self) -> Result<(), RtScheduleError> {
        self.joined = false;
        Ok(())
    }

    fn is_joined(&self) -> bool {
        self.joined
    }
}

#[derive(Debug, Default)]
struct MockStateInner {
    join_calls: AtomicUsize,
    leave_calls: AtomicUsize,
    joined: AtomicBool,
}

/// Shared inspection handle for [`MockAudioWorkgroup`].
#[derive(Debug, Clone)]
pub struct MockWorkgroupState {
    inner: Arc<MockStateInner>,
}

impl MockWorkgroupState {
    /// Number of times `join` was invoked.
    #[must_use]
    pub fn join_calls(&self) -> usize {
        self.inner.join_calls.load(Ordering::Acquire)
    }

    /// Number of times `leave` was invoked.
    #[must_use]
    pub fn leave_calls(&self) -> usize {
        self.inner.leave_calls.load(Ordering::Acquire)
    }

    /// Whether the mock workgroup is currently joined.
    #[must_use]
    pub fn is_joined(&self) -> bool {
        self.inner.joined.load(Ordering::Acquire)
    }
}

/// Deterministic [`AudioWorkgroup`] mock with call counting and error injection.
#[derive(Debug)]
pub struct MockAudioWorkgroup {
    mode: RtScheduleMode,
    join_error: Option<RtScheduleError>,
    leave_error: Option<RtScheduleError>,
    state: Arc<MockStateInner>,
}

impl MockAudioWorkgroup {
    /// Creates a mock workgroup whose `join` succeeds with `mode`.
    #[must_use]
    pub fn new(mode: RtScheduleMode) -> Self {
        Self {
            mode,
            join_error: None,
            leave_error: None,
            state: Arc::new(MockStateInner::default()),
        }
    }

    /// Creates a mock workgroup whose `join` fails with `err`.
    #[must_use]
    pub fn with_join_error(err: RtScheduleError) -> Self {
        Self {
            mode: RtScheduleMode::Standard,
            join_error: Some(err),
            leave_error: None,
            state: Arc::new(MockStateInner::default()),
        }
    }

    /// Returns a handle to observe call counts and joined state after ownership moves into a guard.
    #[must_use]
    pub fn state_handle(&self) -> MockWorkgroupState {
        MockWorkgroupState {
            inner: Arc::clone(&self.state),
        }
    }
}

impl AudioWorkgroup for MockAudioWorkgroup {
    fn join(&mut self, _config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError> {
        self.state.join_calls.fetch_add(1, Ordering::AcqRel);
        if let Some(err) = self.join_error {
            return Err(err);
        }
        if self.state.joined.swap(true, Ordering::AcqRel) {
            return Err(RtScheduleError::AlreadyJoined);
        }
        Ok(self.mode)
    }

    fn leave(&mut self) -> Result<(), RtScheduleError> {
        self.state.leave_calls.fetch_add(1, Ordering::AcqRel);
        self.state.joined.store(false, Ordering::Release);
        if let Some(err) = self.leave_error {
            return Err(err);
        }
        Ok(())
    }

    fn is_joined(&self) -> bool {
        self.state.joined.load(Ordering::Acquire)
    }
}

#[cfg(all(target_os = "macos", not(target_family = "wasm")))]
mod macos {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr;

    use super::{AudioWorkgroup, RtScheduleConfig, RtScheduleError, RtScheduleMode};

    type AudioObjectID = u32;
    type OSStatus = i32;
    type OsWorkgroupT = *mut c_void;
    type MachPortT = u32;
    type KernReturnT = i32;

    const K_AUDIO_OBJECT_SYSTEM_OBJECT: AudioObjectID = 1;
    const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: u32 = u32::from_be_bytes(*b"dOut");
    const K_AUDIO_DEVICE_PROPERTY_IO_THREAD_OS_WORKGROUP: u32 = u32::from_be_bytes(*b"oswg");
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = u32::from_be_bytes(*b"glob");
    const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;

    const THREAD_TIME_CONSTRAINT_POLICY: u32 = 2;
    const THREAD_TIME_CONSTRAINT_POLICY_COUNT: u32 = 4;
    const THREAD_STANDARD_POLICY: u32 = 1;
    const KERN_SUCCESS: KernReturnT = 0;
    const KERN_NO_ACCESS: KernReturnT = 8;
    const KERN_PROTECTION_FAILURE: KernReturnT = 2;

    #[repr(C)]
    struct AudioObjectPropertyAddress {
        selector: u32,
        scope: u32,
        element: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct OsWorkgroupJoinToken {
        opaque: [*mut c_void; 16],
    }

    impl Default for OsWorkgroupJoinToken {
        fn default() -> Self {
            Self {
                opaque: [ptr::null_mut(); 16],
            }
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct MachTimebaseInfo {
        numer: u32,
        denom: u32,
    }

    #[repr(C)]
    struct ThreadTimeConstraintPolicyData {
        period: u32,
        computation: u32,
        constraint: u32,
        preemptible: i32,
    }

    #[link(name = "CoreAudio", kind = "framework")]
    unsafe extern "C" {
        fn AudioObjectGetPropertyData(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            io_data_size: *mut u32,
            out_data: *mut c_void,
        ) -> OSStatus;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    unsafe extern "C" {
        fn os_workgroup_join(wg: OsWorkgroupT, token: *mut OsWorkgroupJoinToken) -> libc::c_int;
        fn os_workgroup_leave(wg: OsWorkgroupT, token: *mut OsWorkgroupJoinToken);
        fn mach_thread_self() -> MachPortT;
        fn mach_timebase_info(info: *mut MachTimebaseInfo) -> KernReturnT;
        fn thread_policy_set(
            thread: MachPortT,
            flavor: u32,
            policy_info: *const i32,
            count: u32,
        ) -> KernReturnT;
    }

    /// macOS CoreAudio `AudioWorkgroup` + Mach `THREAD_TIME_CONSTRAINT_POLICY` implementation.
    pub struct MacOsAudioWorkgroup {
        device_id: Option<AudioObjectID>,
        workgroup: OsWorkgroupT,
        token: OsWorkgroupJoinToken,
        mode: Option<RtScheduleMode>,
    }

    // Safety: `workgroup` and `token` are only accessed mutably through `&mut self` on the owning audio thread.
    unsafe impl Send for MacOsAudioWorkgroup {}

    impl MacOsAudioWorkgroup {
        /// Creates a macOS workgroup adapter targeting the system default output device,
        /// or a specific CoreAudio `AudioObjectID`.
        #[must_use]
        pub fn new(device_id: Option<AudioObjectID>) -> Self {
            Self {
                device_id,
                workgroup: ptr::null_mut(),
                token: OsWorkgroupJoinToken::default(),
                mode: None,
            }
        }

        fn resolve_device_id(&self) -> Result<AudioObjectID, RtScheduleError> {
            if let Some(id) = self.device_id {
                return Ok(id);
            }
            let addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            let mut dev_id: AudioObjectID = 0;
            let mut size = size_of::<AudioObjectID>() as u32;
            let status = unsafe {
                AudioObjectGetPropertyData(
                    K_AUDIO_OBJECT_SYSTEM_OBJECT,
                    &raw const addr,
                    0,
                    ptr::null(),
                    &raw mut size,
                    (&raw mut dev_id).cast::<c_void>(),
                )
            };
            if status != 0 || dev_id == 0 {
                return Err(RtScheduleError::DeviceUnavailable);
            }
            Ok(dev_id)
        }

        fn try_join_workgroup(&mut self, dev_id: AudioObjectID) -> Result<(), RtScheduleError> {
            let addr = AudioObjectPropertyAddress {
                selector: K_AUDIO_DEVICE_PROPERTY_IO_THREAD_OS_WORKGROUP,
                scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            let mut wg: OsWorkgroupT = ptr::null_mut();
            let mut size = size_of::<OsWorkgroupT>() as u32;
            let status = unsafe {
                AudioObjectGetPropertyData(
                    dev_id,
                    &raw const addr,
                    0,
                    ptr::null(),
                    &raw mut size,
                    (&raw mut wg).cast::<c_void>(),
                )
            };
            if status != 0 || wg.is_null() {
                return Err(RtScheduleError::DeviceUnavailable);
            }
            let mut token = OsWorkgroupJoinToken::default();
            let rc = unsafe { os_workgroup_join(wg, &raw mut token) };
            if rc != 0 {
                unsafe { CFRelease(wg.cast_const()) };
                return Err(if rc == libc::EPERM || rc == libc::EACCES {
                    RtScheduleError::PermissionDenied
                } else {
                    RtScheduleError::OsError(rc)
                });
            }
            self.workgroup = wg;
            self.token = token;
            self.mode = Some(RtScheduleMode::WorkgroupJoined);
            Ok(())
        }

        fn try_time_constraint(
            &mut self,
            config: &RtScheduleConfig,
        ) -> Result<(), RtScheduleError> {
            let mut info = MachTimebaseInfo::default();
            let kr_tb = unsafe { mach_timebase_info(&raw mut info) };
            if kr_tb != KERN_SUCCESS || info.numer == 0 || info.denom == 0 {
                return Err(RtScheduleError::OsError(kr_tb));
            }
            let rate = u64::from(config.sample_rate_hz.max(1));
            let frames = u64::from(config.block_frames.max(1));
            let period_ns = (frames * 1_000_000_000) / rate;
            let ticks = ((u128::from(period_ns) * u128::from(info.denom)) / u128::from(info.numer))
                .clamp(1, u128::from(u32::MAX)) as u32;
            let computation = (ticks / 2).max(1);
            let constraint = ((u64::from(ticks) * 85) / 100)
                .clamp(u64::from(computation), u64::from(u32::MAX))
                as u32;
            let policy = ThreadTimeConstraintPolicyData {
                period: ticks,
                computation,
                constraint,
                preemptible: 1,
            };
            let kr = unsafe {
                thread_policy_set(
                    mach_thread_self(),
                    THREAD_TIME_CONSTRAINT_POLICY,
                    (&raw const policy).cast::<i32>(),
                    THREAD_TIME_CONSTRAINT_POLICY_COUNT,
                )
            };
            if kr != KERN_SUCCESS {
                return Err(if kr == KERN_NO_ACCESS || kr == KERN_PROTECTION_FAILURE {
                    RtScheduleError::PermissionDenied
                } else {
                    RtScheduleError::OsError(kr)
                });
            }
            self.mode = Some(RtScheduleMode::TimeConstraint);
            Ok(())
        }
    }

    impl AudioWorkgroup for MacOsAudioWorkgroup {
        fn join(&mut self, config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError> {
            if self.mode.is_some() {
                return Err(RtScheduleError::AlreadyJoined);
            }
            if let Ok(dev_id) = self.resolve_device_id()
                && self.try_join_workgroup(dev_id).is_ok()
            {
                return Ok(RtScheduleMode::WorkgroupJoined);
            }
            self.try_time_constraint(config)?;
            Ok(RtScheduleMode::TimeConstraint)
        }

        fn leave(&mut self) -> Result<(), RtScheduleError> {
            match self.mode.take() {
                None => Ok(()),
                Some(RtScheduleMode::WorkgroupJoined) => {
                    if !self.workgroup.is_null() {
                        unsafe {
                            os_workgroup_leave(self.workgroup, &raw mut self.token);
                            CFRelease(self.workgroup.cast_const());
                        }
                        self.workgroup = ptr::null_mut();
                        self.token = OsWorkgroupJoinToken::default();
                    }
                    Ok(())
                }
                Some(RtScheduleMode::TimeConstraint) => {
                    let empty: [i32; 1] = [0];
                    unsafe {
                        let _ = thread_policy_set(
                            mach_thread_self(),
                            THREAD_STANDARD_POLICY,
                            empty.as_ptr(),
                            0,
                        );
                    }
                    Ok(())
                }
                Some(_) => Ok(()),
            }
        }

        fn is_joined(&self) -> bool {
            self.mode.is_some()
        }
    }

    impl Drop for MacOsAudioWorkgroup {
        fn drop(&mut self) {
            if self.mode.is_some() {
                let _ = self.leave();
            }
        }
    }
}

#[cfg(all(target_os = "macos", not(target_family = "wasm")))]
pub use macos::MacOsAudioWorkgroup;

#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
mod windows {
    use std::ffi::c_void;
    use std::ptr::{self, NonNull};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    use super::{AudioWorkgroup, RtScheduleConfig, RtScheduleError, RtScheduleMode};

    const AVRT_PRIORITY_HIGH: i32 = 1;
    const ERROR_ACCESS_DENIED: u32 = 5;
    /// UTF-16 null-terminated `"Pro Audio\0"`.
    const PRO_AUDIO_TASK_NAME: &[u16] = &[
        b'P' as u16,
        b'r' as u16,
        b'o' as u16,
        b' ' as u16,
        b'A' as u16,
        b'u' as u16,
        b'd' as u16,
        b'i' as u16,
        b'o' as u16,
        0,
    ];

    #[link(name = "avrt")]
    unsafe extern "system" {
        fn AvSetMmThreadCharacteristicsW(
            task_name: *const u16,
            task_index: *mut u32,
        ) -> *mut c_void;
        fn AvRevertMmThreadCharacteristics(avrt_handle: *mut c_void) -> i32;
        fn AvSetMmThreadPriority(avrt_handle: *mut c_void, priority: i32) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLastError() -> u32;
    }

    /// Minimal abstraction over Windows MMCSS thread registration APIs (`avrt.dll`).
    pub trait MmcssApi: Send {
        /// Calls `AvSetMmThreadCharacteristicsW`, returning the Win32 error code on failure.
        fn set_mm_thread_characteristics(
            &mut self,
            task_name: &'static [u16],
            task_index: &mut u32,
        ) -> Result<*mut c_void, u32>;
        /// Calls `AvRevertMmThreadCharacteristics`, returning the Win32 error code on failure.
        fn revert_mm_thread_characteristics(&mut self, handle: *mut c_void) -> Result<(), u32>;
        /// Calls `AvSetMmThreadPriority`, returning the Win32 error code on failure.
        fn set_mm_thread_priority(&mut self, handle: *mut c_void, priority: i32)
        -> Result<(), u32>;
    }

    /// Production [`MmcssApi`] backed directly by `avrt.dll` and `kernel32.dll`.
    #[derive(Debug, Default)]
    pub struct Win32MmcssApi;

    impl MmcssApi for Win32MmcssApi {
        fn set_mm_thread_characteristics(
            &mut self,
            task_name: &'static [u16],
            task_index: &mut u32,
        ) -> Result<*mut c_void, u32> {
            let handle = unsafe { AvSetMmThreadCharacteristicsW(task_name.as_ptr(), task_index) };
            if handle.is_null() {
                Err(unsafe { GetLastError() })
            } else {
                Ok(handle)
            }
        }

        // `MmcssApi` follows ADR 0184's safe trait signature; callers pass handles from `set_mm_thread_characteristics`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        fn revert_mm_thread_characteristics(&mut self, handle: *mut c_void) -> Result<(), u32> {
            let rc = unsafe { AvRevertMmThreadCharacteristics(handle) };
            if rc == 0 {
                Err(unsafe { GetLastError() })
            } else {
                Ok(())
            }
        }

        // `MmcssApi` follows ADR 0184's safe trait signature; callers pass handles from `set_mm_thread_characteristics`.
        #[allow(clippy::not_unsafe_ptr_arg_deref)]
        fn set_mm_thread_priority(
            &mut self,
            handle: *mut c_void,
            priority: i32,
        ) -> Result<(), u32> {
            let rc = unsafe { AvSetMmThreadPriority(handle, priority) };
            if rc == 0 {
                Err(unsafe { GetLastError() })
            } else {
                Ok(())
            }
        }
    }

    #[derive(Debug, Default)]
    struct MockMmcssStateInner {
        set_characteristics_calls: AtomicUsize,
        revert_calls: AtomicUsize,
        set_priority_calls: AtomicUsize,
        last_priority: AtomicI32,
        last_task_name_matches_pro_audio: std::sync::atomic::AtomicBool,
    }

    /// Shared inspection handle for [`MockMmcssApi`].
    #[derive(Debug, Clone)]
    pub struct MockMmcssState {
        inner: Arc<MockMmcssStateInner>,
    }

    impl MockMmcssState {
        /// Number of `set_mm_thread_characteristics` calls.
        #[must_use]
        pub fn set_characteristics_calls(&self) -> usize {
            self.inner.set_characteristics_calls.load(Ordering::Acquire)
        }

        /// Number of `revert_mm_thread_characteristics` calls.
        #[must_use]
        pub fn revert_calls(&self) -> usize {
            self.inner.revert_calls.load(Ordering::Acquire)
        }

        /// Number of `set_mm_thread_priority` calls.
        #[must_use]
        pub fn set_priority_calls(&self) -> usize {
            self.inner.set_priority_calls.load(Ordering::Acquire)
        }

        /// Last priority value passed to `set_mm_thread_priority`.
        #[must_use]
        pub fn last_priority(&self) -> i32 {
            self.inner.last_priority.load(Ordering::Acquire)
        }

        /// Whether the last `task_name` passed matched UTF-16 null-terminated `"Pro Audio\0"`.
        #[must_use]
        pub fn last_task_name_matches_pro_audio(&self) -> bool {
            self.inner
                .last_task_name_matches_pro_audio
                .load(Ordering::Acquire)
        }
    }

    /// Deterministic [`MmcssApi`] test double with call tracking and error injection.
    #[derive(Debug, Default)]
    pub struct MockMmcssApi {
        set_characteristics_error: Option<u32>,
        set_priority_error: Option<u32>,
        revert_error: Option<u32>,
        returned_task_index: u32,
        state: Arc<MockMmcssStateInner>,
    }

    impl MockMmcssApi {
        /// Creates a mock MMCSS API where all calls succeed.
        #[must_use]
        pub fn new() -> Self {
            Self {
                returned_task_index: 42,
                ..Self::default()
            }
        }

        /// Injects a Win32 error code returned by `AvSetMmThreadCharacteristicsW`.
        #[must_use]
        pub const fn with_set_characteristics_error(mut self, code: u32) -> Self {
            self.set_characteristics_error = Some(code);
            self
        }

        /// Injects a Win32 error code returned by `AvSetMmThreadPriority`.
        #[must_use]
        pub const fn with_set_priority_error(mut self, code: u32) -> Self {
            self.set_priority_error = Some(code);
            self
        }

        /// Injects a Win32 error code returned by `AvRevertMmThreadCharacteristics`.
        #[must_use]
        pub const fn with_revert_error(mut self, code: u32) -> Self {
            self.revert_error = Some(code);
            self
        }

        /// Returns a handle to inspect recorded calls after ownership moves into [`WindowsAudioWorkgroup`].
        #[must_use]
        pub fn state_handle(&self) -> MockMmcssState {
            MockMmcssState {
                inner: Arc::clone(&self.state),
            }
        }
    }

    impl MmcssApi for MockMmcssApi {
        fn set_mm_thread_characteristics(
            &mut self,
            task_name: &'static [u16],
            task_index: &mut u32,
        ) -> Result<*mut c_void, u32> {
            self.state
                .set_characteristics_calls
                .fetch_add(1, Ordering::AcqRel);
            self.state
                .last_task_name_matches_pro_audio
                .store(task_name == PRO_AUDIO_TASK_NAME, Ordering::Release);
            if let Some(code) = self.set_characteristics_error {
                return Err(code);
            }
            *task_index = self.returned_task_index;
            Ok(NonNull::<c_void>::dangling().as_ptr())
        }

        fn revert_mm_thread_characteristics(&mut self, _handle: *mut c_void) -> Result<(), u32> {
            self.state.revert_calls.fetch_add(1, Ordering::AcqRel);
            if let Some(code) = self.revert_error {
                return Err(code);
            }
            Ok(())
        }

        fn set_mm_thread_priority(
            &mut self,
            _handle: *mut c_void,
            priority: i32,
        ) -> Result<(), u32> {
            self.state.set_priority_calls.fetch_add(1, Ordering::AcqRel);
            self.state.last_priority.store(priority, Ordering::Release);
            if let Some(code) = self.set_priority_error {
                return Err(code);
            }
            Ok(())
        }
    }

    /// Windows MMCSS (`avrt.dll`) implementation of [`AudioWorkgroup`].
    pub struct WindowsAudioWorkgroup {
        api: Box<dyn MmcssApi>,
        task_name: &'static [u16],
        handle: *mut c_void,
        task_index: u32,
        priority_adjusted: bool,
    }

    // Safety: `handle` is only accessed mutably through `&mut self` on the owning audio thread,
    // and `AvSetMmThreadCharacteristicsW` / `AvRevertMmThreadCharacteristics` are paired there.
    unsafe impl Send for WindowsAudioWorkgroup {}

    impl WindowsAudioWorkgroup {
        /// Creates a new [`WindowsAudioWorkgroup`] backed by `Win32MmcssApi`.
        #[must_use]
        pub fn new() -> Self {
            Self::with_api(Box::new(Win32MmcssApi))
        }

        /// Creates a new [`WindowsAudioWorkgroup`] with an injected [`MmcssApi`].
        #[must_use]
        pub fn with_api(api: Box<dyn MmcssApi>) -> Self {
            Self {
                api,
                task_name: PRO_AUDIO_TASK_NAME,
                handle: ptr::null_mut(),
                task_index: 0,
                priority_adjusted: false,
            }
        }

        /// Returns the MMCSS task index assigned by `AvSetMmThreadCharacteristicsW`.
        #[must_use]
        pub const fn task_index(&self) -> u32 {
            self.task_index
        }

        /// Returns whether `AvSetMmThreadPriority(AVRT_PRIORITY_HIGH)` succeeded on join.
        #[must_use]
        pub const fn is_priority_adjusted(&self) -> bool {
            self.priority_adjusted
        }
    }

    impl Default for WindowsAudioWorkgroup {
        fn default() -> Self {
            Self::new()
        }
    }

    impl AudioWorkgroup for WindowsAudioWorkgroup {
        fn join(&mut self, _config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError> {
            if !self.handle.is_null() {
                return Err(RtScheduleError::AlreadyJoined);
            }
            let mut task_index: u32 = 0;
            let handle = match self
                .api
                .set_mm_thread_characteristics(self.task_name, &mut task_index)
            {
                Ok(h) if !h.is_null() => h,
                Ok(_) => return Err(RtScheduleError::OsError(0)),
                Err(code) => {
                    return Err(if code == ERROR_ACCESS_DENIED {
                        RtScheduleError::PermissionDenied
                    } else {
                        RtScheduleError::OsError(code as i32)
                    });
                }
            };
            self.handle = handle;
            self.task_index = task_index;
            // Priority fine-tuning failure must not abort a valid MMCSS registration (I3).
            self.priority_adjusted = self
                .api
                .set_mm_thread_priority(handle, AVRT_PRIORITY_HIGH)
                .is_ok();
            Ok(RtScheduleMode::RtPriority)
        }

        fn leave(&mut self) -> Result<(), RtScheduleError> {
            if self.handle.is_null() {
                return Ok(());
            }
            let handle = self.handle;
            self.handle = ptr::null_mut();
            self.task_index = 0;
            self.priority_adjusted = false;
            self.api
                .revert_mm_thread_characteristics(handle)
                .map_err(|code| RtScheduleError::OsError(code as i32))
        }

        fn is_joined(&self) -> bool {
            !self.handle.is_null()
        }
    }

    impl Drop for WindowsAudioWorkgroup {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                let _ = self.leave();
            }
        }
    }
}

#[cfg(all(target_os = "windows", not(target_family = "wasm")))]
pub use windows::{MmcssApi, MockMmcssApi, MockMmcssState, Win32MmcssApi, WindowsAudioWorkgroup};

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
mod system_rtkit;

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
mod linux {
    use std::sync::{Arc, Mutex};

    use super::{AudioWorkgroup, RtScheduleConfig, RtScheduleError, RtScheduleMode};

    use super::system_rtkit::{SystemRtKitClient, TIMEOUT};

    const HIGH_PRIORITY_NICE_TARGET: i32 = -11;

    /// `RLIMIT_RTTIME` limits in microseconds (`None` represents `RLIM_INFINITY`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RttimeLimit {
        pub soft_usec: Option<u64>,
        pub hard_usec: Option<u64>,
    }

    /// Limits exposed by `org.freedesktop.RealtimeKit1`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RtKitLimits {
        pub max_realtime_priority: u32,
        pub min_nice_level: i32,
        pub rttime_usec_max: u64,
    }

    /// Synchronous abstraction over `org.freedesktop.RealtimeKit1`, `RLIMIT_RTTIME`, and thread nice.
    pub trait RtKitClient: Send {
        /// Reads `MaxRealtimePriority`, `MinNiceLevel`, and `RTTimeUSecMax`.
        fn limits(&mut self) -> Result<RtKitLimits, RtScheduleError>;
        /// Reads the current process `RLIMIT_RTTIME` soft and hard limits.
        fn get_rlimit_rttime(&self) -> Result<RttimeLimit, RtScheduleError>;
        /// Updates only the `RLIMIT_RTTIME` soft limit (must leave the hard limit unchanged).
        fn set_rlimit_rttime_soft(&mut self, soft_usec: u64) -> Result<(), RtScheduleError>;
        /// Reads the calling thread's current nice value.
        fn get_thread_nice(&self) -> Result<i32, RtScheduleError>;
        /// Restores the calling thread's nice value.
        fn set_thread_nice(&mut self, nice_level: i32) -> Result<(), RtScheduleError>;
        /// Requests `SCHED_RR` / realtime priority for `kernel_tid` via RTKit.
        fn make_thread_realtime(
            &mut self,
            kernel_tid: u64,
            priority: u32,
        ) -> Result<(), RtScheduleError>;
        /// Requests a lower nice value for `kernel_tid` via RTKit.
        fn make_thread_high_priority(
            &mut self,
            kernel_tid: u64,
            nice_level: i32,
        ) -> Result<(), RtScheduleError>;
        /// Releases transport resources that are needed only for startup.
        fn finish_startup(&mut self) {}
    }

    #[derive(Debug)]
    struct MockRtKitStateInner {
        limits_calls: usize,
        get_rlimit_calls: usize,
        set_rlimit_calls: Vec<u64>,
        current_rttime: RttimeLimit,
        get_nice_calls: usize,
        set_nice_calls: Vec<i32>,
        current_nice: i32,
        realtime_calls: Vec<(u64, u32)>,
        high_priority_calls: Vec<(u64, i32)>,
    }

    /// Shared inspection handle for [`MockRtKitClient`].
    #[derive(Debug, Clone)]
    pub struct MockRtKitState {
        inner: Arc<Mutex<MockRtKitStateInner>>,
    }

    impl MockRtKitState {
        /// Number of `limits()` calls.
        #[must_use]
        pub fn limits_calls(&self) -> usize {
            self.inner.lock().expect("mock lock").limits_calls
        }

        /// Number of `get_rlimit_rttime()` calls.
        #[must_use]
        pub fn get_rlimit_calls(&self) -> usize {
            self.inner.lock().expect("mock lock").get_rlimit_calls
        }

        /// Soft limit values passed to `set_rlimit_rttime_soft`.
        #[must_use]
        pub fn set_rlimit_calls(&self) -> Vec<u64> {
            self.inner
                .lock()
                .expect("mock lock")
                .set_rlimit_calls
                .clone()
        }

        /// Current simulated `RLIMIT_RTTIME` limits.
        #[must_use]
        pub fn current_rttime(&self) -> RttimeLimit {
            self.inner.lock().expect("mock lock").current_rttime
        }

        /// Number of `get_thread_nice()` calls.
        #[must_use]
        pub fn get_nice_calls(&self) -> usize {
            self.inner.lock().expect("mock lock").get_nice_calls
        }

        /// Nice values passed to `set_thread_nice`.
        #[must_use]
        pub fn set_nice_calls(&self) -> Vec<i32> {
            self.inner.lock().expect("mock lock").set_nice_calls.clone()
        }

        /// Current simulated thread nice value.
        #[must_use]
        pub fn current_nice(&self) -> i32 {
            self.inner.lock().expect("mock lock").current_nice
        }

        /// Recorded `(kernel_tid, priority)` calls to `make_thread_realtime`.
        #[must_use]
        pub fn realtime_calls(&self) -> Vec<(u64, u32)> {
            self.inner.lock().expect("mock lock").realtime_calls.clone()
        }

        /// Recorded `(kernel_tid, nice_level)` calls to `make_thread_high_priority`.
        #[must_use]
        pub fn high_priority_calls(&self) -> Vec<(u64, i32)> {
            self.inner
                .lock()
                .expect("mock lock")
                .high_priority_calls
                .clone()
        }
    }

    /// Deterministic [`RtKitClient`] test double with call history and error injection.
    #[derive(Debug)]
    pub struct MockRtKitClient {
        limits: Result<RtKitLimits, RtScheduleError>,
        set_rlimit_error: Option<RtScheduleError>,
        get_nice_error: Option<RtScheduleError>,
        set_nice_error: Option<RtScheduleError>,
        realtime_error: Option<RtScheduleError>,
        high_priority_error: Option<RtScheduleError>,
        state: Arc<Mutex<MockRtKitStateInner>>,
    }

    impl MockRtKitClient {
        /// Creates a mock client with the given RTKit limits and initial `RLIMIT_RTTIME`.
        #[must_use]
        pub fn new(limits: RtKitLimits, initial_rttime: RttimeLimit) -> Self {
            Self {
                limits: Ok(limits),
                set_rlimit_error: None,
                get_nice_error: None,
                set_nice_error: None,
                realtime_error: None,
                high_priority_error: None,
                state: Arc::new(Mutex::new(MockRtKitStateInner {
                    limits_calls: 0,
                    get_rlimit_calls: 0,
                    set_rlimit_calls: Vec::new(),
                    current_rttime: initial_rttime,
                    get_nice_calls: 0,
                    set_nice_calls: Vec::new(),
                    current_nice: 0,
                    realtime_calls: Vec::new(),
                    high_priority_calls: Vec::new(),
                })),
            }
        }

        /// Overrides `limits()` to fail with `err`.
        #[must_use]
        pub fn with_limits_error(mut self, err: RtScheduleError) -> Self {
            self.limits = Err(err);
            self
        }

        /// Injects an error returned by `set_rlimit_rttime_soft`.
        #[must_use]
        pub const fn with_set_rlimit_error(mut self, err: RtScheduleError) -> Self {
            self.set_rlimit_error = Some(err);
            self
        }

        /// Sets the initial simulated thread nice value.
        #[must_use]
        pub fn with_initial_nice(self, nice_level: i32) -> Self {
            self.state.lock().expect("mock lock").current_nice = nice_level;
            self
        }

        /// Injects an error returned by `get_thread_nice`.
        #[must_use]
        pub const fn with_get_nice_error(mut self, err: RtScheduleError) -> Self {
            self.get_nice_error = Some(err);
            self
        }

        /// Injects an error returned by `set_thread_nice`.
        #[must_use]
        pub const fn with_set_nice_error(mut self, err: RtScheduleError) -> Self {
            self.set_nice_error = Some(err);
            self
        }

        /// Injects an error returned by `make_thread_realtime`.
        #[must_use]
        pub const fn with_realtime_error(mut self, err: RtScheduleError) -> Self {
            self.realtime_error = Some(err);
            self
        }

        /// Injects an error returned by `make_thread_high_priority`.
        #[must_use]
        pub const fn with_high_priority_error(mut self, err: RtScheduleError) -> Self {
            self.high_priority_error = Some(err);
            self
        }

        /// Returns a handle to inspect recorded calls after ownership moves into [`LinuxAudioWorkgroup`].
        #[must_use]
        pub fn state_handle(&self) -> MockRtKitState {
            MockRtKitState {
                inner: Arc::clone(&self.state),
            }
        }
    }

    impl RtKitClient for MockRtKitClient {
        fn limits(&mut self) -> Result<RtKitLimits, RtScheduleError> {
            self.state.lock().expect("mock lock").limits_calls += 1;
            self.limits
        }

        fn get_rlimit_rttime(&self) -> Result<RttimeLimit, RtScheduleError> {
            let mut inner = self.state.lock().expect("mock lock");
            inner.get_rlimit_calls += 1;
            Ok(inner.current_rttime)
        }

        fn set_rlimit_rttime_soft(&mut self, soft_usec: u64) -> Result<(), RtScheduleError> {
            let mut inner = self.state.lock().expect("mock lock");
            inner.set_rlimit_calls.push(soft_usec);
            if let Some(err) = self.set_rlimit_error {
                return Err(err);
            }
            inner.current_rttime.soft_usec = Some(soft_usec);
            Ok(())
        }

        fn get_thread_nice(&self) -> Result<i32, RtScheduleError> {
            let mut inner = self.state.lock().expect("mock lock");
            inner.get_nice_calls += 1;
            if let Some(err) = self.get_nice_error {
                return Err(err);
            }
            Ok(inner.current_nice)
        }

        fn set_thread_nice(&mut self, nice_level: i32) -> Result<(), RtScheduleError> {
            let mut inner = self.state.lock().expect("mock lock");
            inner.set_nice_calls.push(nice_level);
            if let Some(err) = self.set_nice_error {
                return Err(err);
            }
            inner.current_nice = nice_level;
            Ok(())
        }

        fn make_thread_realtime(
            &mut self,
            kernel_tid: u64,
            priority: u32,
        ) -> Result<(), RtScheduleError> {
            self.state
                .lock()
                .expect("mock lock")
                .realtime_calls
                .push((kernel_tid, priority));
            if let Some(err) = self.realtime_error {
                return Err(err);
            }
            Ok(())
        }

        fn make_thread_high_priority(
            &mut self,
            kernel_tid: u64,
            nice_level: i32,
        ) -> Result<(), RtScheduleError> {
            let mut inner = self.state.lock().expect("mock lock");
            inner.high_priority_calls.push((kernel_tid, nice_level));
            if let Some(err) = self.high_priority_error {
                return Err(err);
            }
            inner.current_nice = nice_level;
            Ok(())
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum LinuxAppliedMode {
        RtKitRealtime,
        SchedFifo,
        RtKitHighPriority { prev_nice: i32 },
    }

    fn current_kernel_tid() -> u64 {
        // SAFETY: `SYS_gettid` takes no arguments and returns the calling thread ID on Linux.
        unsafe { libc::syscall(libc::SYS_gettid) as u64 }
    }

    /// Attempts Stage 1 and retains fetched limits for Stage 3.
    fn try_rtkit_realtime(
        client: &mut dyn RtKitClient,
        kernel_tid: u64,
        config: &RtScheduleConfig,
        use_inherited_limits: bool,
    ) -> Result<u32, (Option<RtKitLimits>, RtScheduleError)> {
        let limits = client.limits().map_err(|err| (None, err))?;
        if limits.max_realtime_priority == 0 || limits.rttime_usec_max == 0 {
            return Err((Some(limits), RtScheduleError::DeviceUnavailable));
        }
        let current = client
            .get_rlimit_rttime()
            .map_err(|err| (Some(limits), err))?;
        if use_inherited_limits {
            if current.soft_usec.is_none_or(|soft| soft == 0)
                || current
                    .hard_usec
                    .is_none_or(|hard| hard == 0 || hard > limits.rttime_usec_max)
            {
                eprintln!(
                    "voxid rtkit: stage=rlimit_rttime required_hard_usec=1..={} inherited_soft_usec={:?} inherited_hard_usec={:?}",
                    limits.rttime_usec_max, current.soft_usec, current.hard_usec
                );
                return Err((Some(limits), RtScheduleError::PermissionDenied));
            }
        } else if current
            .soft_usec
            .is_none_or(|soft| soft > limits.rttime_usec_max)
        {
            let target = current
                .hard_usec
                .map_or(limits.rttime_usec_max, |h| h.min(limits.rttime_usec_max));
            client
                .set_rlimit_rttime_soft(target)
                .map_err(|err| (Some(limits), err))?;
        }
        let priority = u32::from(config.rt_priority).clamp(1, limits.max_realtime_priority);
        client
            .make_thread_realtime(kernel_tid, priority)
            .map_err(|err| (Some(limits), err))?;
        Ok(priority)
    }

    fn confirmed_policy(priority: u32, required_policy: Option<i32>) -> Option<i32> {
        let mut current = libc::sched_param { sched_priority: 0 };
        // SAFETY: pid 0 selects the calling thread and getparam writes a valid sched_param.
        let (policy, rc) = unsafe {
            (
                libc::sched_getscheduler(0),
                libc::sched_getparam(0, &raw mut current),
            )
        };
        let base = policy & !libc::SCHED_RESET_ON_FORK;
        (rc == 0
            && matches!(base, libc::SCHED_FIFO | libc::SCHED_RR)
            && required_policy.is_none_or(|required| base == required)
            && u32::try_from(current.sched_priority) == Ok(priority))
        .then_some(policy)
    }

    /// Returns the previous nice level when Stage 3 is applied.
    fn try_rtkit_high_priority(
        client: &mut dyn RtKitClient,
        kernel_tid: u64,
        limits: RtKitLimits,
    ) -> Result<Option<i32>, RtScheduleError> {
        if limits.min_nice_level >= 0 {
            return Ok(None);
        }
        let nice_level = HIGH_PRIORITY_NICE_TARGET
            .max(limits.min_nice_level)
            .clamp(-20, 19);
        let prev_nice = client.get_thread_nice()?;
        client.make_thread_high_priority(kernel_tid, nice_level)?;
        Ok(Some(prev_nice))
    }

    /// Linux real-time thread priority adapter (RTKit staged escalation + `SCHED_FIFO` fallback).
    pub struct LinuxAudioWorkgroup {
        mode: Option<LinuxAppliedMode>,
        fallback_reason: Option<RtScheduleError>,
        prev_policy: libc::c_int,
        prev_param: libc::sched_param,
        rtkit: Option<Box<dyn RtKitClient>>,
        timer_startup: bool,
    }

    impl LinuxAudioWorkgroup {
        /// Creates a new [`LinuxAudioWorkgroup`] without an RTKit client (Stage 2 `SCHED_FIFO` only).
        #[must_use]
        pub fn new() -> Self {
            Self {
                mode: None,
                fallback_reason: None,
                prev_policy: libc::SCHED_OTHER,
                prev_param: libc::sched_param { sched_priority: 0 },
                rtkit: None,
                timer_startup: false,
            }
        }

        /// Creates a new [`LinuxAudioWorkgroup`] with an injected [`RtKitClient`].
        #[must_use]
        pub fn with_rtkit(client: Box<dyn RtKitClient>) -> Self {
            Self {
                mode: None,
                fallback_reason: None,
                prev_policy: libc::SCHED_OTHER,
                prev_param: libc::sched_param { sched_priority: 0 },
                rtkit: Some(client),
                timer_startup: false,
            }
        }
    }

    pub(crate) fn enter_linux_timer(
        config: &RtScheduleConfig,
    ) -> super::RtWorkgroupGuard<LinuxAudioWorkgroup> {
        let mut workgroup = LinuxAudioWorkgroup::with_rtkit(Box::new(SystemRtKitClient::new()));
        workgroup.timer_startup = true;
        super::RtWorkgroupGuard::enter(workgroup, config)
    }

    impl Default for LinuxAudioWorkgroup {
        fn default() -> Self {
            Self::new()
        }
    }

    impl LinuxAudioWorkgroup {
        fn join_inner(
            &mut self,
            config: &RtScheduleConfig,
        ) -> Result<RtScheduleMode, RtScheduleError> {
            if self.mode.is_some() {
                return Err(RtScheduleError::AlreadyJoined);
            }
            let pthread_id = unsafe { libc::pthread_self() };
            let mut prev_policy: libc::c_int = libc::SCHED_OTHER;
            let mut prev_param = libc::sched_param { sched_priority: 0 };
            let get_rc = unsafe {
                libc::pthread_getschedparam(pthread_id, &raw mut prev_policy, &raw mut prev_param)
            };
            if get_rc == 0 {
                self.prev_policy = prev_policy;
                self.prev_param = prev_param;
            }

            if self.timer_startup {
                // SAFETY: pid 0 selects the calling thread.
                let policy = unsafe { libc::sched_getscheduler(0) };
                if policy >= 0 {
                    self.prev_policy = policy;
                }
            }
            let kernel_tid = current_kernel_tid();
            let mut cached_limits: Option<RtKitLimits> = None;

            // Stage 1: RTKit::MakeThreadRealtime
            let mut rtkit_error = RtScheduleError::DeviceUnavailable;
            if let Some(client) = self.rtkit.as_mut() {
                match try_rtkit_realtime(client.as_mut(), kernel_tid, config, self.timer_startup) {
                    Ok(priority) => {
                        let policy = self
                            .timer_startup
                            .then(|| confirmed_policy(priority, None))
                            .flatten();
                        if let Some(policy) = policy {
                            eprintln!(
                                "voxid rtkit: outcome=confirmed route=rtkit tid={kernel_tid} policy={policy} priority={priority}"
                            );
                        } else if self.timer_startup {
                            eprintln!(
                                "voxid rtkit: stage=verify_rtkit tid={kernel_tid} error=policy_or_priority_mismatch"
                            );
                            // The reply may have changed policy, even if it did not match the request.
                            self.restore_timer_policy()?;
                        }
                        if policy.is_some() || !self.timer_startup {
                            self.mode = Some(LinuxAppliedMode::RtKitRealtime);
                            self.fallback_reason = None;
                            return Ok(RtScheduleMode::RtPriority);
                        }
                    }
                    Err((limits, err)) => {
                        if err == TIMEOUT && limits.is_some() {
                            eprintln!(
                                "voxid rtkit: outcome=reply_timeout route=rtkit tid={kernel_tid}"
                            );
                            return Err(err);
                        }
                        cached_limits = limits;
                        rtkit_error = err;
                    }
                }
            }

            // Stage 2: Direct SCHED_FIFO
            let prio = i32::from(config.rt_priority.clamp(1, 99));
            let rt_param = libc::sched_param {
                sched_priority: prio,
            };
            let rc = unsafe {
                libc::pthread_setschedparam(pthread_id, libc::SCHED_FIFO, &raw const rt_param)
            };
            if rc == 0 {
                let policy = self
                    .timer_startup
                    .then(|| confirmed_policy(prio as u32, Some(libc::SCHED_FIFO)))
                    .flatten();
                if let Some(policy) = policy {
                    eprintln!(
                        "voxid rtkit: outcome=confirmed route=fifo tid={kernel_tid} policy={policy} priority={prio} rtkit_error={rtkit_error}"
                    );
                } else if self.timer_startup {
                    eprintln!(
                        "voxid rtkit: stage=verify_fifo tid={kernel_tid} error=policy_or_priority_mismatch"
                    );
                    self.restore_timer_policy()?;
                }
                if policy.is_some() || !self.timer_startup {
                    self.mode = Some(LinuxAppliedMode::SchedFifo);
                    self.fallback_reason = None;
                    return Ok(RtScheduleMode::RtPriority);
                }
            }
            let stage2_err = if rc == libc::EPERM || rc == libc::EACCES {
                RtScheduleError::PermissionDenied
            } else if rc == 0 {
                RtScheduleError::DeviceUnavailable
            } else {
                RtScheduleError::OsError(rc)
            };

            // Stage 3: RTKit::MakeThreadHighPriority (degraded Standard mode with saved nice)
            if let Some(client) = self.rtkit.as_mut()
                && let Some(limits) = cached_limits
            {
                match try_rtkit_high_priority(client.as_mut(), kernel_tid, limits) {
                    Ok(Some(prev_nice)) => {
                        if self.timer_startup {
                            eprintln!(
                                "voxid rtkit: outcome=fallback route=nice tid={kernel_tid} rtkit_error={rtkit_error} fifo_error={stage2_err}"
                            );
                        }
                        self.mode = Some(LinuxAppliedMode::RtKitHighPriority { prev_nice });
                        self.fallback_reason = Some(stage2_err);
                        return Ok(RtScheduleMode::Standard);
                    }
                    Err(TIMEOUT) if self.timer_startup => {
                        eprintln!("voxid rtkit: outcome=reply_timeout route=nice tid={kernel_tid}");
                        return Err(TIMEOUT);
                    }
                    _ => {}
                }
            }

            if self.timer_startup {
                eprintln!(
                    "voxid rtkit: outcome=fallback route=standard tid={kernel_tid} rtkit_error={rtkit_error} fifo_error={stage2_err}"
                );
            }
            self.mode = None;
            self.fallback_reason = None;
            Err(stage2_err)
        }

        fn restore_timer_policy(&self) -> Result<(), RtScheduleError> {
            // SAFETY: pid 0 selects the calling thread, and prev_param was read at join.
            let rc = unsafe {
                let policy = libc::sched_getscheduler(0);
                let reset_flag = if policy >= 0 {
                    policy & libc::SCHED_RESET_ON_FORK
                } else {
                    0
                };
                libc::sched_setscheduler(
                    0,
                    self.prev_policy | reset_flag,
                    &raw const self.prev_param,
                )
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(RtScheduleError::OsError(
                    std::io::Error::last_os_error()
                        .raw_os_error()
                        .unwrap_or(libc::EIO),
                ))
            }
        }
    }

    impl AudioWorkgroup for LinuxAudioWorkgroup {
        fn join(&mut self, config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError> {
            let result = self.join_inner(config);
            if self.timer_startup
                && let Some(client) = self.rtkit.as_mut()
            {
                client.finish_startup();
            }
            result
        }

        fn leave(&mut self) -> Result<(), RtScheduleError> {
            self.fallback_reason = None;
            let Some(mode) = self.mode.take() else {
                return Ok(());
            };
            match mode {
                LinuxAppliedMode::RtKitRealtime | LinuxAppliedMode::SchedFifo
                    if self.timer_startup =>
                {
                    self.restore_timer_policy()
                }
                LinuxAppliedMode::RtKitRealtime | LinuxAppliedMode::SchedFifo => {
                    let pthread_id = unsafe { libc::pthread_self() };
                    let rc = unsafe {
                        libc::pthread_setschedparam(
                            pthread_id,
                            self.prev_policy,
                            &raw const self.prev_param,
                        )
                    };
                    if rc == 0 {
                        Ok(())
                    } else {
                        Err(RtScheduleError::OsError(rc))
                    }
                }
                LinuxAppliedMode::RtKitHighPriority { prev_nice } => {
                    if let Some(client) = self.rtkit.as_mut() {
                        client.set_thread_nice(prev_nice)
                    } else {
                        Ok(())
                    }
                }
            }
        }

        fn is_joined(&self) -> bool {
            self.mode.is_some()
        }

        fn fallback_reason(&self) -> Option<RtScheduleError> {
            self.fallback_reason
        }
    }

    impl Drop for LinuxAudioWorkgroup {
        fn drop(&mut self) {
            if self.mode.is_some() {
                let _ = self.leave();
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        const LIMITS: RtKitLimits = RtKitLimits {
            max_realtime_priority: 20,
            min_nice_level: -10,
            rttime_usec_max: 100_000,
        };

        #[test]
        fn adr0268_i1_i3_requests_current_tid_and_preserves_inherited_limits() {
            for hard_usec in [100_000, 99_999] {
                let limit = RttimeLimit {
                    soft_usec: Some(10_000),
                    hard_usec: Some(hard_usec),
                };
                let mut client = MockRtKitClient::new(LIMITS, limit);
                let state = client.state_handle();
                let tid = current_kernel_tid();
                assert_eq!(
                    try_rtkit_realtime(&mut client, tid, &RtScheduleConfig::default(), true),
                    Ok(20),
                );
                assert_eq!(state.realtime_calls(), [(tid, 20)]);
                assert_eq!(state.current_rttime(), limit);
                assert!(state.set_rlimit_calls().is_empty());
            }
        }

        #[test]
        fn adr0268_i3_a2_invalid_inherited_limits_skip_realtime_request() {
            for limit in [
                RttimeLimit {
                    soft_usec: Some(90_000),
                    hard_usec: None,
                },
                RttimeLimit {
                    soft_usec: Some(90_000),
                    hard_usec: Some(100_001),
                },
                RttimeLimit {
                    soft_usec: Some(0),
                    hard_usec: Some(100_000),
                },
                RttimeLimit {
                    soft_usec: Some(0),
                    hard_usec: Some(0),
                },
            ] {
                let mut client = MockRtKitClient::new(LIMITS, limit);
                let state = client.state_handle();
                assert!(
                    try_rtkit_realtime(
                        &mut client,
                        current_kernel_tid(),
                        &RtScheduleConfig::default(),
                        true
                    )
                    .is_err()
                );
                assert_eq!(state.current_rttime(), limit);
                assert!(state.set_rlimit_calls().is_empty());
                assert!(state.realtime_calls().is_empty());
            }
        }

        #[test]
        fn adr0268_i4_acknowledgment_does_not_imply_kernel_realtime_policy() {
            let worker = std::thread::spawn(|| {
                let standard = libc::sched_param { sched_priority: 0 };
                // SAFETY: This is a dedicated test thread and priority 0 is valid for SCHED_OTHER.
                let result = unsafe {
                    libc::sched_setscheduler(
                        0,
                        libc::SCHED_OTHER | libc::SCHED_RESET_ON_FORK,
                        &raw const standard,
                    )
                };
                assert_eq!(result, 0);
                assert_eq!(confirmed_policy(1, None), None);
            });
            worker.join().unwrap();
        }

        #[test]
        fn adr0268_i2_i5_a2_unconfirmed_reply_is_not_followed_by_another_request() {
            let client = MockRtKitClient::new(
                LIMITS,
                RttimeLimit {
                    soft_usec: Some(100_000),
                    hard_usec: Some(100_000),
                },
            )
            .with_realtime_error(TIMEOUT);
            let state = client.state_handle();
            let mut workgroup = LinuxAudioWorkgroup::with_rtkit(Box::new(client));
            workgroup.timer_startup = true;
            let guard =
                super::super::RtWorkgroupGuard::enter(workgroup, &RtScheduleConfig::default());
            assert_eq!(guard.outcome().mode, RtScheduleMode::Standard);
            assert_eq!(guard.outcome().fallback_reason, Some(TIMEOUT));
            assert_eq!(state.realtime_calls().len(), 1);
            assert!(state.high_priority_calls().is_empty());
        }
    }
}

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
pub use linux::{
    LinuxAudioWorkgroup, MockRtKitClient, MockRtKitState, RtKitClient, RtKitLimits, RttimeLimit,
};

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
pub(crate) use linux::enter_linux_timer;
