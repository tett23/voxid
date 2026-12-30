#[cfg(unix)]
use std::fs::{File, OpenOptions};
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const CAP: usize = 4;
const ROUNDS: u64 = 1_000;
const MAP_BYTES: usize = 4096;
#[cfg(unix)]
const MAP_SHARED: i32 = 1;
#[cfg(unix)]
const PROT_READ: i32 = 1;
#[cfg(unix)]
const PROT_WRITE: i32 = 2;

#[cfg(unix)]
unsafe extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn munmap(addr: *mut u8, len: usize) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileMappingW(
        file: *mut std::ffi::c_void,
        attributes: *mut std::ffi::c_void,
        protection: u32,
        maximum_size_high: u32,
        maximum_size_low: u32,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn OpenFileMappingW(
        access: u32,
        inherit_handle: i32,
        name: *const u16,
    ) -> *mut std::ffi::c_void;
    fn MapViewOfFile(
        mapping: *mut std::ffi::c_void,
        access: u32,
        offset_high: u32,
        offset_low: u32,
        bytes: usize,
    ) -> *mut u8;
    fn UnmapViewOfFile(address: *mut u8) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

#[repr(C)]
struct Face {
    write_pos: AtomicU64,
    slots: [AtomicU32; CAP],
}

impl Face {
    fn new() -> Self {
        Self {
            write_pos: AtomicU64::new(0),
            slots: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }
}

#[repr(C)]
struct Shared {
    epoch: AtomicU64,
    switch: AtomicU64,
    ack_switch: AtomicU64,
    read_pos: AtomicU64,
    phase: AtomicU64,
    stale_rejected: AtomicU32,
    faces: [Face; 2],
}

impl Shared {
    fn new() -> Self {
        Self {
            epoch: AtomicU64::new(1),
            switch: AtomicU64::new(0),
            ack_switch: AtomicU64::new(0),
            read_pos: AtomicU64::new(0),
            phase: AtomicU64::new(0),
            stale_rejected: AtomicU32::new(0),
            faces: [Face::new(), Face::new()],
        }
    }
}

struct Mapping {
    ptr: *mut Shared,
    #[cfg(windows)]
    handle: *mut std::ffi::c_void,
}

impl Mapping {
    #[cfg(unix)]
    fn open_file(file: &File) -> Self {
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(), MAP_BYTES, PROT_READ | PROT_WRITE,
                MAP_SHARED, file.as_raw_fd(), 0,
            )
        };
        assert_ne!(ptr as isize, -1, "mmap: {}", std::io::Error::last_os_error());
        assert_eq!((ptr as usize) % std::mem::align_of::<Shared>(), 0);
        Self { ptr: ptr.cast() }
    }

    #[cfg(windows)]
    fn open_named(name: &str, create: bool) -> Self {
        const PAGE_READWRITE: u32 = 0x04;
        const FILE_MAP_WRITE: u32 = 0x0002;
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = if create {
            unsafe {
                CreateFileMappingW(
                    (-1_isize) as *mut std::ffi::c_void,
                    std::ptr::null_mut(), PAGE_READWRITE, 0, MAP_BYTES as u32,
                    wide.as_ptr(),
                )
            }
        } else {
            unsafe { OpenFileMappingW(FILE_MAP_WRITE, 0, wide.as_ptr()) }
        };
        assert!(!handle.is_null(), "mapping handle: {}", std::io::Error::last_os_error());
        let ptr = unsafe { MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, MAP_BYTES) };
        assert!(!ptr.is_null(), "MapViewOfFile: {}", std::io::Error::last_os_error());
        assert_eq!((ptr as usize) % std::mem::align_of::<Shared>(), 0);
        Self { ptr: ptr.cast(), handle }
    }

    fn shared(&self) -> &Shared {
        unsafe { &*self.ptr }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        #[cfg(unix)]
        assert_eq!(unsafe { munmap(self.ptr.cast(), MAP_BYTES) }, 0);
        #[cfg(windows)]
        {
            assert_ne!(unsafe { UnmapViewOfFile(self.ptr.cast()) }, 0);
            assert_ne!(unsafe { CloseHandle(self.handle) }, 0);
        }
    }
}

fn wait_for(phase: &AtomicU64, expected: u64) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while phase.load(Ordering::Relaxed) < expected {
        assert!(Instant::now() < deadline, "timeout at phase {}", expected);
        std::thread::yield_now();
    }
    assert_eq!(phase.load(Ordering::Relaxed), expected);
}

fn wait_for_value(value: &AtomicU64, expected: u64) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while value.load(Ordering::Acquire) != expected {
        assert!(Instant::now() < deadline, "timeout waiting for {}", expected);
        std::thread::yield_now();
    }
}

fn can_append(position: u64, read_pos: u64) -> bool {
    read_pos <= position
        && read_pos
            .checked_add(CAP as u64)
            .is_some_and(|end| position < end)
}

fn reader(shared: &Shared) {
    let observed_epoch = shared.epoch.load(Ordering::Acquire);
    assert_eq!(observed_epoch, 1);
    for round in 0..ROUNDS {
        let base = round * 2;
        let face_index = (round % 2) as usize;
        let switch = ((face_index as u64) << 63) | (base + 1);
        let phase = round * 4;
        wait_for(&shared.phase, phase + 1);
        assert_eq!(shared.epoch.load(Ordering::Acquire), observed_epoch);
        wait_for_value(&shared.switch, switch);
        let face = &shared.faces[face_index];
        wait_for_value(&face.write_pos, base + 2);
        // Release the writer before reading the first two slots. It may append
        // to slot 2 while this process reads slots 0 and 1.
        shared.phase.store(phase + 2, Ordering::Relaxed);
        assert_eq!(face.slots[(base as usize) % CAP].load(Ordering::Relaxed), round as u32 * 3 + 1);
        assert_eq!(face.slots[(base as usize + 1) % CAP].load(Ordering::Relaxed), round as u32 * 3 + 2);

        wait_for(&shared.phase, phase + 3);
        wait_for_value(&face.write_pos, base + 3);
        assert_eq!(face.slots[(base as usize + 2) % CAP].load(Ordering::Relaxed), round as u32 * 3 + 3);
        shared.read_pos.store(base + 2, Ordering::Release);
        shared.ack_switch.store(switch, Ordering::Release);
        shared.phase.store(phase + 4, Ordering::Relaxed);
    }
    wait_for(&shared.phase, ROUNDS * 4 + 1);
    wait_for_value(&shared.epoch, 2);
    assert_ne!(shared.epoch.load(Ordering::Acquire), observed_epoch);
    shared.stale_rejected.store(1, Ordering::Release);
}

fn writer(shared: &Shared) {
    for round in 0..ROUNDS {
        let base = round * 2;
        let face_index = (round % 2) as usize;
        let switch = ((face_index as u64) << 63) | (base + 1);
        let phase = round * 4;
        if round > 0 {
            let prior_face = ((round - 1) % 2) as u64;
            let prior_switch = (prior_face << 63) | (base - 1);
            assert_eq!(shared.ack_switch.load(Ordering::Acquire), prior_switch);
            assert!(shared.read_pos.load(Ordering::Acquire) >= base);
        }
        let face = &shared.faces[face_index];
        face.slots[(base as usize) % CAP].store(round as u32 * 3 + 1, Ordering::Relaxed);
        face.slots[(base as usize + 1) % CAP].store(round as u32 * 3 + 2, Ordering::Relaxed);
        face.write_pos.store(base + 2, Ordering::Release);
        shared.switch.store(switch, Ordering::Release);
        shared.phase.store(phase + 1, Ordering::Relaxed);

        wait_for(&shared.phase, phase + 2);
        assert!(can_append(base + 2, base));
        assert!(!can_append(base + CAP as u64, base));
        face.slots[(base as usize + 2) % CAP].store(round as u32 * 3 + 3, Ordering::Relaxed);
        face.write_pos.store(base + 3, Ordering::Release);
        shared.phase.store(phase + 3, Ordering::Relaxed);
        wait_for(&shared.phase, phase + 4);
        wait_for_value(&shared.ack_switch, switch);
    }
    shared.epoch.store(2, Ordering::Release);
    shared.phase.store(ROUNDS * 4 + 1, Ordering::Relaxed);
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    assert_eq!(args.len(), 3, "usage: probe writer|reader PATH_OR_NAME");
    if args[1] == "reader" {
        #[cfg(unix)]
        let mapping = {
            let file = OpenOptions::new().read(true).write(true).open(Path::new(&args[2])).unwrap();
            Mapping::open_file(&file)
        };
        #[cfg(windows)]
        let mapping = Mapping::open_named(&args[2], false);
        reader(mapping.shared());
        return;
    }
    assert_eq!(args[1], "writer");
    #[cfg(unix)]
    let (mapping, name) = {
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(Path::new(&args[2])).unwrap();
        file.set_len(MAP_BYTES as u64).unwrap();
        (Mapping::open_file(&file), args[2].clone())
    };
    #[cfg(windows)]
    let (mapping, name) = {
        let name = format!("Local\\voxid-0267-{}-{}", std::process::id(), args[2]);
        (Mapping::open_named(&name, true), name)
    };
    unsafe { mapping.ptr.write(Shared::new()) };
    assert!(!can_append(u64::MAX, u64::MAX));
    let mut child = Command::new(&args[0]).args(["reader", &name]).spawn().unwrap();
    writer(mapping.shared());
    assert!(child.wait().unwrap().success());
    assert_eq!(mapping.shared().stale_rejected.load(Ordering::Acquire), 1);
    println!("rounds={ROUNDS} append={ROUNDS} boundary={ROUNDS} ack={ROUNDS} stale_epoch_rejected=1");
}
