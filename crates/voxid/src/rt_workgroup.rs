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
    /// Applied Linux `RTKit` or `SCHED_FIFO` real-time priority.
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
            Ok(mode) => Self {
                workgroup,
                outcome: RtScheduleOutcome {
                    mode,
                    fallback_reason: None,
                },
                active: true,
            },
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

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
mod linux {
    use super::{AudioWorkgroup, RtScheduleConfig, RtScheduleError, RtScheduleMode};

    /// Linux real-time thread priority adapter (`SCHED_FIFO` with safe fallback).
    pub struct LinuxAudioWorkgroup {
        joined: bool,
        prev_policy: libc::c_int,
        prev_param: libc::sched_param,
    }

    impl LinuxAudioWorkgroup {
        /// Creates a new [`LinuxAudioWorkgroup`].
        #[must_use]
        pub fn new() -> Self {
            Self {
                joined: false,
                prev_policy: libc::SCHED_OTHER,
                prev_param: libc::sched_param { sched_priority: 0 },
            }
        }
    }

    impl Default for LinuxAudioWorkgroup {
        fn default() -> Self {
            Self::new()
        }
    }

    impl AudioWorkgroup for LinuxAudioWorkgroup {
        fn join(&mut self, config: &RtScheduleConfig) -> Result<RtScheduleMode, RtScheduleError> {
            if self.joined {
                return Err(RtScheduleError::AlreadyJoined);
            }
            let tid = unsafe { libc::pthread_self() };
            let mut prev_policy: libc::c_int = libc::SCHED_OTHER;
            let mut prev_param = libc::sched_param { sched_priority: 0 };
            let get_rc = unsafe {
                libc::pthread_getschedparam(tid, &raw mut prev_policy, &raw mut prev_param)
            };
            if get_rc == 0 {
                self.prev_policy = prev_policy;
                self.prev_param = prev_param;
            }

            let prio = i32::from(config.rt_priority.clamp(1, 99));
            let rt_param = libc::sched_param {
                sched_priority: prio,
            };
            let rc =
                unsafe { libc::pthread_setschedparam(tid, libc::SCHED_FIFO, &raw const rt_param) };
            if rc == 0 {
                self.joined = true;
                return Ok(RtScheduleMode::RtPriority);
            }
            if rc == libc::EPERM || rc == libc::EACCES {
                return Err(RtScheduleError::PermissionDenied);
            }
            Err(RtScheduleError::OsError(rc))
        }

        fn leave(&mut self) -> Result<(), RtScheduleError> {
            if !self.joined {
                return Ok(());
            }
            self.joined = false;
            let tid = unsafe { libc::pthread_self() };
            let rc = unsafe {
                libc::pthread_setschedparam(tid, self.prev_policy, &raw const self.prev_param)
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(RtScheduleError::OsError(rc))
            }
        }

        fn is_joined(&self) -> bool {
            self.joined
        }
    }

    impl Drop for LinuxAudioWorkgroup {
        fn drop(&mut self) {
            if self.joined {
                let _ = self.leave();
            }
        }
    }
}

#[cfg(all(target_os = "linux", not(target_family = "wasm")))]
pub use linux::LinuxAudioWorkgroup;
