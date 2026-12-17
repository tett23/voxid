use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MemoryAudioBackend, RealtimeAudioSlice,
    VirtualDeviceSpec,
};

struct CountingAllocator;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static DEALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING.with(|c| {
            if c.get() {
                ALLOC_COUNT.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        COUNTING.with(|c| {
            if c.get() {
                DEALLOC_COUNT.with(|n| n.set(n.get() + 1));
            }
        });
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn adr0002_i6_a2_realtime_callback_performs_zero_heap_allocations() {
    let mut backend = MemoryAudioBackend::new();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "rt-in".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(2),
            name: "rt-out".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();

    let mut in_buf = [0.25_f32; 128 * 2];
    let mut out_buf = [0.0_f32; 128 * 2];

    ALLOC_COUNT.with(|n| n.set(0));
    DEALLOC_COUNT.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));

    let mut in_slice = RealtimeAudioSlice {
        id: DeviceId(1),
        direction: DeviceDirection::Input,
        enabled: true,
        samples: &mut in_buf,
    };
    backend.process_realtime_slice(&mut in_slice);

    let mut out_slice = RealtimeAudioSlice {
        id: DeviceId(2),
        direction: DeviceDirection::Output,
        enabled: true,
        samples: &mut out_buf,
    };
    backend.process_realtime_slice(&mut out_slice);

    COUNTING.with(|c| c.set(false));

    let allocs = ALLOC_COUNT.with(|n| n.get());
    let deallocs = DEALLOC_COUNT.with(|n| n.get());
    assert_eq!(allocs, 0, "real-time callback must not allocate");
    assert_eq!(deallocs, 0, "real-time callback must not deallocate");
}
