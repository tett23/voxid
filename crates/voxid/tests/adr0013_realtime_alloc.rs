use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use voxid::capture::{CaptureBridgePool, CaptureSlotConfig};
use voxid::config::{
    AppAudioSelector, InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind,
    VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};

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
fn adr0013_i4_a3_spsc_capture_bridge_performs_zero_heap_allocations() {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "mic-1".to_string(),
        name: "USB Mic".to_string(),
        enabled: true,
        source_kind: InputSourceKind::PhysicalDevice,
        app_selector: None,
        driver_device: Some("usb-mic-uid".to_string()),
        audio_file: None,
        gain_db: 0.0,
        pan: 0.0,
        mute: false,
        solo: InputSoloMode::Off,
        phase_invert: false,
        delay_ms: 0.0,
        bypass: false,
    });
    cfg.inputs.push(InputDevice {
        id: "app-1".to_string(),
        name: "App Audio".to_string(),
        enabled: true,
        source_kind: InputSourceKind::Application,
        app_selector: Some(AppAudioSelector {
            bundle_id: Some("com.example.App".to_string()),
            process_name: Some("App".to_string()),
            pid: Some(100),
        }),
        driver_device: None,
        audio_file: None,
        gain_db: 0.0,
        pan: 0.0,
        mute: false,
        solo: InputSoloMode::Off,
        phase_invert: false,
        delay_ms: 0.0,
        bypass: false,
    });
    cfg.outputs.push(OutputDevice {
        id: "main".to_string(),
        name: "Main Out".to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor: true,
    });

    let mut runtime = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    let mut pool = CaptureBridgePool::new(
        &[
            CaptureSlotConfig::new("mic-1", 44_100, 1024),
            CaptureSlotConfig::new("app-1", 48_000, 1024),
        ],
        128,
    );

    let mic_producer = pool.producer(0).unwrap();
    let app_producer = pool.producer(1).unwrap();

    // Producer side pushes samples (including 44.1 kHz resampling on mic_producer).
    mic_producer.push_stereo_frames(&vec![[0.25, 0.25]; 256]);
    app_producer.push_stereo_frames(&vec![[0.5, 0.5]; 128]);

    let mut out_main = vec![[0.0_f32; 2]; 128];
    let mut out_mon = vec![[0.0_f32; 2]; 128];

    // Warm up one block or directly measure audio-thread consumption.
    ALLOC_COUNT.with(|n| n.set(0));
    DEALLOC_COUNT.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));

    let processed =
        pool.process_runtime_block(&mut runtime, &mut [&mut out_main], &mut out_mon, 128);

    COUNTING.with(|c| c.set(false));

    assert_eq!(processed, 128);
    assert_eq!(
        ALLOC_COUNT.with(|n| n.get()),
        0,
        "audio thread SPSC capture consumption must not allocate"
    );
    assert_eq!(
        DEALLOC_COUNT.with(|n| n.get()),
        0,
        "audio thread SPSC capture consumption must not deallocate"
    );
}
