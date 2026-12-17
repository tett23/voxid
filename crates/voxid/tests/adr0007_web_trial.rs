//! Tests for ADR 0007: browser trial Wasm build and WASI build
//! (docs/adr/0007-wasm-browser-trial-and-wasi-build.md).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, MemoryAudioBackend, RealtimeAudioSlice,
    VirtualDeviceSpec,
};
use voxid::config::{
    AudioSettings, InputDevice, InputSoloMode, MixerSend, OutputDevice, SendTap, VoxidConfig,
};
use voxid::web_trial::{
    BrowserTrialBannerState, CapabilityStatus, DemoAudioSource, FeatureAvailability, RuntimeTarget,
    TelemetryTransport, UnavailableReason, WebAudioBridgeConfig, WorkletMixerProcessor,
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

fn sample_trial_config() -> VoxidConfig {
    VoxidConfig {
        schema_version: 1,
        audio: AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 128,
        },
        active_snapshot: Some("browser-demo".to_string()),
        active_profile: None,
        monitor_device: None,
        inputs: vec![InputDevice {
            id: "mic".to_string(),
            name: "Mic".to_string(),
            enabled: true,
            source_kind: voxid::config::InputSourceKind::Virtual,
            app_selector: None,
            driver_device: None,
            audio_file: None,
            gain_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: InputSoloMode::Off,
            phase_invert: false,
            delay_ms: 0.0,
            bypass: false,
        }],
        outputs: vec![OutputDevice {
            id: "main".to_string(),
            name: "Main".to_string(),
            enabled: true,
            target_kind: voxid::config::OutputTargetKind::Virtual,
            driver_device: None,
            gain_db: 0.0,
            mute: false,
            monitor: true,
        }],
        groups: Vec::new(),
        sends: vec![MixerSend {
            input_id: "mic".to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        }],
        graph: None,
    }
}

#[test]
fn adr0007_i1_feature_availability_by_runtime_target() {
    let native = FeatureAvailability::for_target(RuntimeTarget::Native);
    assert_eq!(native.virtual_audio_devices, CapabilityStatus::Available);
    assert_eq!(native.obs_integration, CapabilityStatus::Available);
    assert_eq!(native.mic_input, CapabilityStatus::Available);
    assert_eq!(native.bundled_sample_sources, CapabilityStatus::Available);
    assert_eq!(native.local_fs_config_sync, CapabilityStatus::Available);

    let browser = FeatureAvailability::for_target(RuntimeTarget::BrowserDemo);
    assert_eq!(
        browser.virtual_audio_devices,
        CapabilityStatus::Unavailable {
            reason: UnavailableReason::RequiresNativeDriver,
        }
    );
    assert_eq!(
        browser.obs_integration,
        CapabilityStatus::Unavailable {
            reason: UnavailableReason::RequiresNativeDriver,
        }
    );
    assert_eq!(
        browser.local_fs_config_sync,
        CapabilityStatus::Unavailable {
            reason: UnavailableReason::BrowserSandboxRestriction,
        }
    );
    assert_eq!(browser.mic_input, CapabilityStatus::Available);
    assert_eq!(browser.bundled_sample_sources, CapabilityStatus::Available);

    let wasi = FeatureAvailability::for_target(RuntimeTarget::WasiHeadless);
    assert_eq!(
        wasi.virtual_audio_devices,
        CapabilityStatus::Unavailable {
            reason: UnavailableReason::HeadlessEnvironment,
        }
    );
    assert_eq!(
        wasi.obs_integration,
        CapabilityStatus::Unavailable {
            reason: UnavailableReason::HeadlessEnvironment,
        }
    );
    assert_eq!(
        wasi.mic_input,
        CapabilityStatus::Unavailable {
            reason: UnavailableReason::HeadlessEnvironment,
        }
    );
    assert_eq!(wasi.bundled_sample_sources, CapabilityStatus::Available);
}

#[test]
fn adr0007_i2_webaudio_bridge_rejects_invalid_rate_or_quantum() {
    assert!(WebAudioBridgeConfig::new(44_100, 128, true).is_err());
    assert!(WebAudioBridgeConfig::new(48_000, 256, true).is_err());
    assert!(WebAudioBridgeConfig::new(48_000, 0, false).is_err());

    let isolated =
        WebAudioBridgeConfig::new(48_000, 128, true).expect("48 kHz / 128 frames must be accepted");
    assert_eq!(isolated.sample_rate_hz, 48_000);
    assert_eq!(isolated.render_quantum_frames, 128);
    assert_eq!(
        isolated.telemetry_transport(),
        TelemetryTransport::SharedArrayBufferRing
    );

    let fallback = WebAudioBridgeConfig::new(48_000, 128, false)
        .expect("48 kHz / 128 frames without COOP/COEP must be accepted");
    assert_eq!(
        fallback.telemetry_transport(),
        TelemetryTransport::MessagePortBatch
    );
}

#[test]
fn adr0007_i3_worklet_mixer_step_zero_allocations() {
    let config = sample_trial_config();
    let mut processor =
        WorkletMixerProcessor::new(config).expect("valid config must build worklet processor");
    let mut in_buf = [0.25_f32; 128 * 2];
    let mut out_buf = [0.0_f32; 128 * 2];

    // Warm up one quantum before measuring allocations.
    processor.process_quantum_interleaved(&in_buf, &mut out_buf);
    in_buf.fill(0.125);
    out_buf.fill(0.0);

    ALLOC_COUNT.with(|n| n.set(0));
    DEALLOC_COUNT.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));

    processor.process_quantum_interleaved(&in_buf, &mut out_buf);

    COUNTING.with(|c| c.set(false));

    assert_eq!(
        ALLOC_COUNT.with(|n| n.get()),
        0,
        "worklet quantum processing must perform zero heap allocations"
    );
    assert_eq!(
        DEALLOC_COUNT.with(|n| n.get()),
        0,
        "worklet quantum processing must perform zero heap deallocations"
    );
    assert!(
        out_buf.iter().any(|s| s.abs() > 0.01),
        "processed stereo output must contain non-silent audio"
    );
}

#[test]
fn adr0007_i4_browser_banner_state_reflects_source_and_restrictions() {
    let mut banner = BrowserTrialBannerState::new(RuntimeTarget::BrowserDemo);
    assert!(!banner.audio_context_running);
    assert!(banner.is_native_only_disabled());
    assert_eq!(
        banner.availability.virtual_audio_devices,
        CapabilityStatus::Unavailable {
            reason: UnavailableReason::RequiresNativeDriver,
        }
    );

    // Switching source before AudioContext starts must succeed and stay consistent.
    banner.set_active_source(DemoAudioSource::Microphone);
    assert_eq!(banner.active_source, DemoAudioSource::Microphone);
    assert!(!banner.audio_context_running);
    assert!(banner.is_native_only_disabled());

    // Starting AudioContext and switching back to bundled sample must preserve restrictions.
    banner.set_audio_context_running(true);
    banner.set_active_source(DemoAudioSource::BundledSample {
        preset_id: "default-48k-stereo".to_string(),
    });
    assert!(banner.audio_context_running);
    assert!(banner.is_native_only_disabled());
    assert_eq!(
        banner.active_source,
        DemoAudioSource::BundledSample {
            preset_id: "default-48k-stereo".to_string(),
        }
    );
}

#[test]
fn adr0007_i5_i6_a4_wasi_memory_backend_parity() {
    let cfg = sample_trial_config();
    let toml = cfg.to_toml_string().expect("config must serialize");
    let parsed = VoxidConfig::from_toml_str(&toml).expect("config must parse");
    parsed.validate().expect("parsed config must validate");

    let mut backend = MemoryAudioBackend::new();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "wasi-in".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add input device");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(2),
            name: "wasi-out".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add output device");

    let mut in_buf = [0.5_f32; 128 * 2];
    let mut out_buf = [0.0_f32; 128 * 2];
    let mut in_slice = RealtimeAudioSlice {
        id: DeviceId(1),
        direction: DeviceDirection::Input,
        enabled: true,
        samples: &mut in_buf,
    };
    backend.process_realtime_slice(&mut in_slice);

    let mut processor = WorkletMixerProcessor::new(parsed).expect("processor");
    processor.process_quantum_interleaved(&in_buf, &mut out_buf);

    let written_frames = backend
        .write_ring_frames(DeviceId(2), &out_buf)
        .expect("write output ring");
    assert_eq!(written_frames, 128);

    let mut pulled = [0.0_f32; 128 * 2];
    let mut out_slice = RealtimeAudioSlice {
        id: DeviceId(2),
        direction: DeviceDirection::Output,
        enabled: true,
        samples: &mut pulled,
    };
    backend.process_realtime_slice(&mut out_slice);
    assert!(pulled.iter().all(|s| s.is_finite()));
    assert!(pulled.iter().any(|s| s.abs() > 0.01));
}
