//! Platform-abstracted monotonic clock and process RSS inspection.

/// Returns monotonic nanoseconds since an arbitrary epoch.
///
/// On `wasm32-unknown-unknown`, returns `0` unless a custom provider was
/// registered via [`set_wasm_clock_provider`].
#[must_use]
pub fn now_ns() -> u64 {
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        use std::sync::OnceLock;
        use std::time::Instant;
        static START: OnceLock<Instant> = OnceLock::new();
        let start = START.get_or_init(Instant::now);
        start.elapsed().as_nanos() as u64
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let ptr = WASM_CLOCK_PROVIDER.load(core::sync::atomic::Ordering::Relaxed);
        if ptr == 0 {
            0
        } else {
            // Safety: `ptr` was stored from a `fn() -> u64` pointer via `set_wasm_clock_provider`.
            let f: fn() -> u64 = unsafe { core::mem::transmute(ptr) };
            f()
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
static WASM_CLOCK_PROVIDER: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(0);

/// Registers a monotonic nanosecond clock provider on `wasm32-unknown-unknown`.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn set_wasm_clock_provider(provider: fn() -> u64) {
    WASM_CLOCK_PROVIDER.store(provider as usize, core::sync::atomic::Ordering::Relaxed);
}

/// Returns the current process resident set size (RSS) in bytes when supported.
///
/// Returns `None` on `wasm32` and unsupported platforms.
#[must_use]
pub fn read_process_rss_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        read_macos_rss_bytes()
    }

    #[cfg(target_os = "linux")]
    {
        read_linux_rss_bytes()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn read_macos_rss_bytes() -> Option<u64> {
    const MACH_TASK_BASIC_INFO: u32 = 20;
    const KERN_SUCCESS: i32 = 0;

    #[repr(C)]
    struct TimeValue {
        seconds: i32,
        microseconds: i32,
    }

    #[repr(C)]
    struct MachTaskBasicInfo {
        virtual_size: u64,
        resident_size: u64,
        resident_size_max: u64,
        user_time: TimeValue,
        system_time: TimeValue,
        policy: i32,
        suspend_count: i32,
    }

    unsafe extern "C" {
        fn mach_task_self() -> u32;
        fn task_info(
            target_task: u32,
            flavor: u32,
            task_info_out: *mut MachTaskBasicInfo,
            task_info_out_cnt: *mut u32,
        ) -> i32;
    }

    let mut info = core::mem::MaybeUninit::<MachTaskBasicInfo>::zeroed();
    let mut count =
        (core::mem::size_of::<MachTaskBasicInfo>() / core::mem::size_of::<u32>()) as u32;
    // Safety: `info` is properly aligned and sized for `MACH_TASK_BASIC_INFO`.
    let kr = unsafe {
        task_info(
            mach_task_self(),
            MACH_TASK_BASIC_INFO,
            info.as_mut_ptr(),
            &mut count,
        )
    };
    if kr == KERN_SUCCESS {
        // Safety: `task_info` succeeded and initialized `info`.
        let info = unsafe { info.assume_init() };
        Some(info.resident_size)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn read_linux_rss_bytes() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let resident_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    // Safety: `sysconf(_SC_PAGESIZE)` is thread-safe and returns > 0 on Linux.
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if page_size <= 0 {
        return None;
    }
    Some(resident_pages.saturating_mul(page_size as u64))
}
