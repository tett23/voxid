use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MemoryAudioBackend, RealtimeAudioSlice,
    VirtualDeviceSpec,
};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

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

    reset_thread_counters();
    set_thread_counting(true);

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

    set_thread_counting(false);

    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    assert_eq!(allocs, 0, "real-time callback must not allocate");
    assert_eq!(deallocs, 0, "real-time callback must not deallocate");
}
