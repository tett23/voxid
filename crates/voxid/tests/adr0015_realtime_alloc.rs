//! Zero-allocation real-time audio-thread test for ADR 0015 (I7, A3).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use voxid::config::{
    AudioFileSourceConfig, InputDevice, InputSoloMode, InputSourceKind, MixerSend, OutputDevice,
    OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, EngineCommand, RuntimeMode};
use voxid::file_source::{DecodedAudioClip, FilePlaybackMode};
use voxid::io::{AudioIoDriver, MemoryIoDriver};
use voxid::mixer::{InputId, StereoFrame};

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
fn adr0015_i7_a3_audio_thread_io_and_file_playback_zero_alloc_and_free() {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "mic".to_string(),
        name: "Mic".to_string(),
        enabled: true,
        source_kind: InputSourceKind::PhysicalDevice,
        app_selector: None,
        driver_device: Some("mic-uid".to_string()),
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
        id: "bgm".to_string(),
        name: "BGM".to_string(),
        enabled: true,
        source_kind: InputSourceKind::LoopAudio,
        app_selector: None,
        driver_device: None,
        audio_file: Some(AudioFileSourceConfig {
            path: "bgm.wav".to_string(),
            auto_play: true,
        }),
        gain_db: 0.0,
        pan: 0.0,
        mute: false,
        solo: InputSoloMode::Off,
        phase_invert: false,
        delay_ms: 0.0,
        bypass: false,
    });
    cfg.inputs.push(InputDevice {
        id: "sfx".to_string(),
        name: "SFX".to_string(),
        enabled: true,
        source_kind: InputSourceKind::OneShotAudio,
        app_selector: None,
        driver_device: None,
        audio_file: Some(AudioFileSourceConfig {
            path: "sfx.wav".to_string(),
            auto_play: false,
        }),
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
        name: "Main".to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor: true,
    });
    for id in ["mic", "bgm", "sfx"] {
        cfg.sends.push(MixerSend {
            input_id: id.to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        });
    }

    let bgm_clip = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.1_f32, 0.1_f32]; 100]),
    };
    let sfx_clip = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.3_f32, 0.3_f32]; 64]),
    };
    let sfx_replacement = DecodedAudioClip {
        sample_rate_hz: 48_000,
        frames: Arc::from(vec![[0.4_f32, 0.4_f32]; 64]),
    };

    let mut runtime = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    runtime
        .send_command(EngineCommand::LoadFileClip {
            id: InputId(1),
            mode: FilePlaybackMode::Loop,
            clip: bgm_clip,
            auto_play: true,
        })
        .unwrap();
    runtime
        .send_command(EngineCommand::LoadFileClip {
            id: InputId(2),
            mode: FilePlaybackMode::OneShot,
            clip: sfx_clip,
            auto_play: false,
        })
        .unwrap();

    let graph = runtime.take_graph().unwrap();
    let mut driver = MemoryIoDriver::new(128, 3, 1);
    driver.start(graph).unwrap();

    // Pre-enqueue commands before measurement window (including clip replacement).
    runtime
        .send_command(EngineCommand::LoadFileClip {
            id: InputId(2),
            mode: FilePlaybackMode::OneShot,
            clip: sfx_replacement,
            auto_play: false,
        })
        .unwrap();
    runtime
        .send_command(EngineCommand::TriggerOneShot { id: InputId(2) })
        .unwrap();

    let mic_frames: [StereoFrame; 128] = [[0.05, -0.05]; 128];
    driver.push_input_frames(0, &mic_frames);

    // Warm up one block outside measurement if needed, then measure steady-state & replacement.
    ALLOC_COUNT.with(|n| n.set(0));
    DEALLOC_COUNT.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));

    driver.process_once().unwrap();
    driver.process_once().unwrap();

    COUNTING.with(|c| c.set(false));

    let allocs = ALLOC_COUNT.with(|n| n.get());
    let deallocs = DEALLOC_COUNT.with(|n| n.get());
    assert_eq!(allocs, 0, "audio thread must perform zero heap allocations");
    assert_eq!(
        deallocs, 0,
        "audio thread must perform zero heap deallocations"
    );

    // Control thread reclaims old clip cleanly outside audio thread.
    assert!(runtime.drain_returned_clips() >= 1);
}
