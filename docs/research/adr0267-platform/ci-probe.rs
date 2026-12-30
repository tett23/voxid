//! Native scheduling and page-lock probe for the stream switch ADRs.
use std::io;
use std::ptr::NonNull;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

const STREAM_BYTES: usize = 49_152_000;
const CLIP_BYTES: usize = 512 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(5);

fn status(result: io::Result<()>) -> String {
    match result {
        Ok(()) => "ok".into(),
        Err(error) => error.to_string(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let workers: usize = args
        .next()
        .ok_or("missing runnable worker count")?
        .parse()?;
    let seconds: u64 = args.next().ok_or("missing measurement duration")?.parse()?;
    if workers == 0 || seconds == 0 || args.next().is_some() {
        return Err("expected a positive worker count and measurement duration".into());
    }

    println!(
        "os={} arch={} cpus={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        thread::available_parallelism()?.get()
    );
    let shared = platform::Mapping::new(STREAM_BYTES, true)?;
    let clips = platform::Mapping::new(CLIP_BYTES, false)?;
    let stream_lock = status(unsafe { platform::lock(shared.ptr, STREAM_BYTES) });
    let clip_lock = status(unsafe { platform::lock(clips.ptr, CLIP_BYTES) });
    println!("stream_bytes={STREAM_BYTES} stream_lock={stream_lock}");
    println!("clip_bytes={CLIP_BYTES} clip_lock={clip_lock}");

    // Each worker remains runnable after the startup barrier, even when descheduled.
    let started = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let joins: Vec<_> = (0..workers)
        .map(|_| {
            let started = Arc::clone(&started);
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .stack_size(128 * 1024)
                .spawn(move || {
                    started.fetch_add(1, Ordering::Release);
                    while !stop.load(Ordering::Relaxed) {
                        for _ in 0..64 {
                            std::hint::spin_loop();
                        }
                    }
                })
        })
        .collect::<io::Result<_>>()?;
    let startup = Instant::now();
    while started.load(Ordering::Acquire) != workers {
        if startup.elapsed() > Duration::from_secs(90) {
            return Err("not all load workers started within 90 seconds".into());
        }
        thread::sleep(Duration::from_millis(10));
    }
    println!("runnable_load_workers={workers} duration_s={seconds} tick_ms=5");
    platform::print_load("start");

    let (rt, samples, longest) = thread::spawn(move || {
        let rt = platform::Realtime::request();
        println!(
            "realtime={}",
            match &rt {
                Ok(_) => "ok".into(),
                Err(error) => error.to_string(),
            }
        );
        let start = Instant::now();
        let mut last = start;
        let mut longest = Duration::ZERO;
        let mut samples = 0_u64;
        while last.duration_since(start) < Duration::from_secs(seconds) {
            thread::sleep(TICK);
            let now = Instant::now();
            longest = longest.max(now.duration_since(last));
            samples += 1;
            last = now;
        }
        (rt.is_ok(), samples, longest)
    })
    .join()
    .map_err(|_| "measurement thread panicked")?;
    stop.store(true, Ordering::Relaxed);
    for worker in joins {
        worker.join().map_err(|_| "load worker panicked")?;
    }
    platform::print_load("end");
    println!(
        "samples={samples} max_gap_ms={:.3} realtime_granted={rt}",
        longest.as_secs_f64() * 1000.0
    );
    if longest > Duration::from_secs(1) {
        println!("suggested_face_seconds={:.3}", longest.as_secs_f64() * 2.0);
    }
    if longest > Duration::from_millis(2500) {
        return Err(
            "the required face duration exceeds the ADR stop threshold of 5 seconds".into(),
        );
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::ffi::{c_int, c_void};

    #[repr(C)]
    struct SchedParam {
        priority: c_int,
    }

    unsafe extern "C" {
        fn mmap(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, length: usize) -> c_int;
        fn mlock(addr: *const c_void, length: usize) -> c_int;
        fn sched_setscheduler(pid: c_int, policy: c_int, param: *const SchedParam) -> c_int;
    }

    pub struct Mapping {
        pub ptr: NonNull<u8>,
        bytes: usize,
    }

    impl Mapping {
        pub fn new(bytes: usize, shared: bool) -> io::Result<Self> {
            let map_kind = if shared { 1 } else { 2 }; // MAP_SHARED / MAP_PRIVATE
            // SAFETY: An anonymous read/write mapping of this size needs no valid fd.
            let addr = unsafe { mmap(std::ptr::null_mut(), bytes, 3, map_kind | 0x20, -1, 0) };
            if addr as isize == -1 {
                return Err(io::Error::last_os_error());
            }
            let ptr = NonNull::new(addr.cast()).ok_or_else(|| io::Error::other("null mapping"))?;
            Ok(Self { ptr, bytes })
        }
    }
    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: This is the mapping returned by mmap and still owned by self.
            unsafe {
                munmap(self.ptr.as_ptr().cast(), self.bytes);
            }
        }
    }
    pub unsafe fn lock(addr: NonNull<u8>, bytes: usize) -> io::Result<()> {
        // SAFETY: The caller supplies the full live mapping.
        let result = unsafe { mlock(addr.as_ptr().cast(), bytes) };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    pub struct Realtime;
    impl Realtime {
        pub fn request() -> io::Result<Self> {
            // SAFETY: pid 0 means this thread. The kernel reads the initialized parameter.
            let result = unsafe { sched_setscheduler(0, 1, &SchedParam { priority: 1 }) };
            if result == 0 {
                Ok(Self)
            } else {
                Err(io::Error::last_os_error())
            }
        }
    }
    pub fn print_load(phase: &str) {
        if let Ok(load) = std::fs::read_to_string("/proc/loadavg") {
            println!("{phase}_loadavg={}", load.trim());
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::c_void;
    type Handle = *mut c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileMappingW(
            file: Handle,
            attributes: *mut c_void,
            protect: u32,
            size_high: u32,
            size_low: u32,
            name: *const u16,
        ) -> Handle;
        fn MapViewOfFile(
            mapping: Handle,
            access: u32,
            offset_high: u32,
            offset_low: u32,
            bytes: usize,
        ) -> *mut c_void;
        fn UnmapViewOfFile(addr: *const c_void) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn VirtualLock(addr: *const c_void, bytes: usize) -> i32;
    }
    #[link(name = "avrt")]
    unsafe extern "system" {
        fn AvSetMmThreadCharacteristicsW(task: *const u16, index: *mut u32) -> Handle;
        fn AvRevertMmThreadCharacteristics(handle: Handle) -> i32;
    }
    pub struct Mapping {
        pub ptr: NonNull<u8>,
    }
    impl Mapping {
        pub fn new(bytes: usize, _: bool) -> io::Result<Self> {
            // SAFETY: INVALID_HANDLE_VALUE makes an unnamed paging-file mapping.
            let handle = unsafe {
                CreateFileMappingW(
                    -1_isize as Handle,
                    std::ptr::null_mut(),
                    4,
                    0,
                    u32::try_from(bytes).map_err(io::Error::other)?,
                    std::ptr::null(),
                )
            };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: The handle covers exactly bytes, with read/write access.
            let addr = unsafe { MapViewOfFile(handle, 6, 0, 0, bytes) };
            let ptr = NonNull::new(addr.cast()).ok_or_else(io::Error::last_os_error);
            // SAFETY: The view, if created, retains the underlying mapping.
            unsafe {
                CloseHandle(handle);
            }
            Ok(Self { ptr: ptr? })
        }
    }
    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: self owns this mapped view.
            unsafe {
                UnmapViewOfFile(self.ptr.as_ptr().cast());
            }
        }
    }
    pub unsafe fn lock(addr: NonNull<u8>, bytes: usize) -> io::Result<()> {
        // SAFETY: The caller supplies the full live view.
        let result = unsafe { VirtualLock(addr.as_ptr().cast(), bytes) };
        if result != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    pub struct Realtime(Handle);
    impl Realtime {
        pub fn request() -> io::Result<Self> {
            let task: Vec<u16> = "Pro Audio".encode_utf16().chain([0]).collect();
            let mut index = 0;
            // SAFETY: task is NUL-terminated and index is valid for the call.
            let handle = unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut index) };
            if handle.is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(handle))
            }
        }
    }
    impl Drop for Realtime {
        fn drop(&mut self) {
            // SAFETY: The handle is reverted on the same thread that registered it.
            unsafe {
                AvRevertMmThreadCharacteristics(self.0);
            }
        }
    }
    pub fn print_load(_: &str) {}
}
