mod common;

use voxid::backend::{AudioBackendError, DeviceLifecycleState};
use voxid::capture::{CaptureBridgePool, CaptureSlotConfig};
use voxid::catalog::{
    AudioSourceCatalog, CatalogCapabilities, CatalogDeviceEntry, CatalogSnapshot,
    MockAudioSourceCatalog, add_input_from_catalog, add_output_from_catalog,
};
use voxid::config::{
    AppAudioSelector, InputDevice, InputSoloMode, InputSourceKind, MixerSend, OutputDevice,
    OutputTargetKind, SendTap, VoxidConfig,
};
use voxid::driver::{
    Compatibility, DriverInstallState, DriverStatus, MicrophonePermission, Platform,
    PreflightWarning, SHM_PROTOCOL_VERSION, SystemAudioPermission, evaluate_preflight,
};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};

#[test]
fn adr0013_i1_a1_legacy_config_defaults_to_virtual_source_and_target() {
    let legacy_toml = r#"
schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

[[inputs]]
id = "in-1"
name = "Mic 1"
enabled = true
driver_device = "Voxid Virtual In 1"
gain_db = 0.0
pan = 0.0
mute = false
solo = "off"
phase_invert = false
delay_ms = 0.0
bypass = false

[[outputs]]
id = "out-1"
name = "Main Out"
enabled = true
driver_device = "Voxid Virtual Out 1"
gain_db = 0.0
mute = false
"#;

    let cfg = VoxidConfig::from_toml_str(legacy_toml).expect("legacy config should parse");
    cfg.validate().expect("legacy config should validate");
    assert_eq!(cfg.inputs[0].source_kind, InputSourceKind::Virtual);
    assert_eq!(cfg.inputs[0].app_selector, None);
    assert_eq!(cfg.outputs[0].target_kind, OutputTargetKind::Virtual);
}

#[test]
fn adr0013_i2_a1_application_source_requires_non_empty_selector() {
    let mut cfg_missing_selector = VoxidConfig::default();
    cfg_missing_selector.inputs.push(InputDevice {
        id: "app-1".to_string(),
        name: "Discord".to_string(),
        enabled: true,
        source_kind: InputSourceKind::Application,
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
        channel_mode: Default::default(),
        eq: Default::default(),
        mute_system_output: false,
    });
    assert!(
        cfg_missing_selector.validate().is_err(),
        "application source without selector must fail validation"
    );

    let mut cfg_empty_selector = cfg_missing_selector.clone();
    cfg_empty_selector.inputs[0].app_selector = Some(AppAudioSelector {
        bundle_id: Some("   ".to_string()),
        process_name: None,
        pid: Some(1234),
    });
    assert!(
        cfg_empty_selector.validate().is_err(),
        "application source with whitespace-only selector must fail validation"
    );

    let mut cfg_valid = cfg_missing_selector;
    cfg_valid.inputs[0].app_selector = Some(AppAudioSelector {
        bundle_id: Some("com.hnc.Discord".to_string()),
        process_name: None,
        pid: None,
    });
    cfg_valid
        .validate()
        .expect("bundle_id-only selector must validate");

    let serialized = cfg_valid.to_toml_string().expect("serialize");
    let roundtrip = VoxidConfig::from_toml_str(&serialized).expect("roundtrip parse");
    assert_eq!(cfg_valid.normalized(), roundtrip.normalized());
}

#[test]
fn adr0013_i3_a4_unsupported_catalog_capability_rejects_app_and_system_audio() {
    let mut catalog = MockAudioSourceCatalog::new(CatalogSnapshot {
        capabilities: CatalogCapabilities {
            supports_physical_inputs: true,
            supports_physical_outputs: false,
            supports_application_audio: false,
            supports_system_audio: false,
        },
        physical_inputs: vec![CatalogDeviceEntry {
            uid: "browser-mic-1".to_string(),
            name: "Browser Microphone".to_string(),
            channels: 2,
            sample_rate_hz: 48_000,
            is_default: true,
        }],
        physical_outputs: Vec::new(),
        applications: Vec::new(),
        system_audio_available: false,
    });

    let snap = catalog.snapshot().expect("snapshot");
    assert!(snap.physical_outputs.is_empty());
    assert!(snap.applications.is_empty());
    assert!(!snap.system_audio_available);

    let mut cfg = VoxidConfig::default();
    let app_err = add_input_from_catalog(
        &cfg,
        &snap,
        "app-discord",
        "Discord",
        InputSourceKind::Application,
        None,
        Some(AppAudioSelector {
            bundle_id: Some("com.hnc.Discord".to_string()),
            process_name: Some("Discord".to_string()),
            pid: Some(42),
        }),
    )
    .expect_err("unsupported application audio must fail");
    assert!(matches!(app_err, AudioBackendError::BackendUnavailable(_)));
    assert_eq!(cfg.inputs.len(), 0);

    let sys_err = add_input_from_catalog(
        &cfg,
        &snap,
        "sys-audio",
        "System Audio",
        InputSourceKind::SystemAudio,
        None,
        None,
    )
    .expect_err("unsupported system audio must fail");
    assert!(matches!(sys_err, AudioBackendError::BackendUnavailable(_)));
    assert_eq!(cfg.inputs.len(), 0);

    let out_err = add_output_from_catalog(
        &cfg,
        &snap,
        "phys-out",
        "Speakers",
        OutputTargetKind::PhysicalDevice,
        Some("speaker-1".to_string()),
    )
    .expect_err("unsupported physical output must fail");
    assert!(matches!(out_err, AudioBackendError::BackendUnavailable(_)));
    assert_eq!(cfg.outputs.len(), 0);

    // Physical input is supported on browser demo.
    cfg = add_input_from_catalog(
        &cfg,
        &snap,
        "browser-mic",
        "Browser Mic",
        InputSourceKind::PhysicalDevice,
        Some("browser-mic-1".to_string()),
        None,
    )
    .expect("supported physical input should succeed");
    assert_eq!(cfg.inputs.len(), 1);
}

#[test]
fn adr0013_i5_a3_disconnect_or_app_exit_faults_channel_without_stopping_engine() {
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
        channel_mode: Default::default(),
        eq: Default::default(),
        mute_system_output: false,
    });
    cfg.inputs.push(InputDevice {
        id: "app-1".to_string(),
        name: "Music App".to_string(),
        enabled: true,
        source_kind: InputSourceKind::Application,
        app_selector: Some(AppAudioSelector {
            bundle_id: Some("com.example.Music".to_string()),
            process_name: Some("Music".to_string()),
            pid: Some(777),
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
        channel_mode: Default::default(),
        eq: Default::default(),
        mute_system_output: false,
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
        eq: Default::default(),
    });
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.sends.push(MixerSend {
        input_id: "app-1".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });

    let mut runtime = AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon)
        .expect("runtime");
    let mut pool = CaptureBridgePool::new(
        &[
            CaptureSlotConfig::new("mic-1", 48_000, 1024),
            CaptureSlotConfig::new("app-1", 48_000, 1024),
        ],
        128,
    );

    let mic_producer = pool.producer(0).expect("mic producer");
    let app_producer = pool.producer(1).expect("app producer");

    // Push audio into both channels.
    mic_producer.push_stereo_frames(&vec![[0.5, 0.5]; 128]);
    app_producer.push_stereo_frames(&vec![[0.25, 0.25]; 128]);

    let mut out_main = vec![[0.0_f32; 2]; 128];
    let mut out_mon = vec![[0.0_f32; 2]; 128];
    let processed =
        pool.process_runtime_block(&mut runtime, &mut [&mut out_main], &mut out_mon, 128);
    assert_eq!(processed, 128);
    assert_eq!(pool.slot_state(0), Some(DeviceLifecycleState::Enabled));
    assert_eq!(pool.slot_state(1), Some(DeviceLifecycleState::Enabled));
    assert!(out_mon[0][0] > 0.1);

    // Simulate app exit / disconnect on channel 1.
    app_producer.mark_faulted();
    mic_producer.push_stereo_frames(&vec![[0.5, 0.5]; 128]);
    app_producer.push_stereo_frames(&vec![[0.9, 0.9]; 128]);

    let mut out_main_2 = vec![[0.0_f32; 2]; 128];
    let mut out_mon_2 = vec![[0.0_f32; 2]; 128];
    let processed_2 =
        pool.process_runtime_block(&mut runtime, &mut [&mut out_main_2], &mut out_mon_2, 128);
    assert_eq!(processed_2, 128);
    assert_eq!(pool.slot_state(0), Some(DeviceLifecycleState::Enabled));
    assert_eq!(pool.slot_state(1), Some(DeviceLifecycleState::Faulted));
    // Faulted channel produces silence, healthy channel continues.
    assert!(pool.last_read_slice(1).iter().all(|f| *f == [0.0, 0.0]));
    assert!(pool.last_read_slice(0).iter().any(|f| f[0] > 0.4));
    assert!(out_mon_2[0][0] > 0.1);
}

#[test]
fn adr0013_i6_preflight_reports_system_audio_permission_without_blocking_virtual() {
    let status = DriverStatus {
        platform: Platform::MacOs,
        install: DriverInstallState::NotInstalled,
        engine_version: "0.1.0".to_string(),
        engine_protocol_version: SHM_PROTOCOL_VERSION,
        compatibility: Compatibility::Compatible,
        microphone: MicrophonePermission::Denied,
        system_audio: SystemAudioPermission::Denied,
        pipewire: None,
    };

    let cfg = VoxidConfig::default();
    let report = evaluate_preflight(&status, &cfg);
    assert!(report.virtual_routing_ready);
    assert_eq!(report.microphone, MicrophonePermission::Denied);
    assert_eq!(report.system_audio, SystemAudioPermission::Denied);
    assert!(
        report
            .warnings
            .contains(&PreflightWarning::MicrophonePermissionNotAuthorized(
                MicrophonePermission::Denied
            ))
    );
    assert!(
        report
            .warnings
            .contains(&PreflightWarning::SystemAudioPermissionNotAuthorized(
                SystemAudioPermission::Denied
            ))
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0013_nonexistent_pid_application_tap_fails_gracefully_and_faults_slot() {
    use voxid::engine::AudioGraph;
    use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "app-missing".to_string(),
        name: "Missing App".to_string(),
        enabled: true,
        source_kind: InputSourceKind::Application,
        app_selector: Some(AppAudioSelector {
            bundle_id: Some("com.example.NonexistentApp".to_string()),
            process_name: Some("NonexistentApp".to_string()),
            pid: Some(999_999_999),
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
        channel_mode: Default::default(),
        eq: Default::default(),
        mute_system_output: false,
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
        eq: Default::default(),
    });
    cfg.validate().expect("config should validate");

    #[cfg(target_os = "macos")]
    {
        let pool =
            CaptureBridgePool::new(&[CaptureSlotConfig::new("app-missing", 48_000, 1024)], 128);
        let producer = pool.producer(0).expect("producer");
        let selector = cfg.inputs[0].app_selector.as_ref().expect("selector");
        let err =
            voxid::io_macos::MacOsProcessTapStream::open_application(selector, producer, Some(128))
                .err()
                .expect("nonexistent PID must return Err");
        assert!(!err.to_string().is_empty());
    }

    let (_cmd_tx, cmd_rx) =
        voxid::engine::EngineCommandQueue::new(voxid::engine::DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = voxid::ui_state::WaveformRing::new(64);
    let graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");
    let mut driver = PlatformAudioIoDriver::new(128);
    common::isolate_driver(&mut driver);
    driver
        .start_with_config(graph, &cfg)
        .expect("driver should start gracefully even when app tap fails");
    #[cfg(target_os = "macos")]
    assert_eq!(driver.stats().faulted_slots, 1);
    let stopped = driver.stop().expect("driver stop");
    assert!(stopped.is_some());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0013_system_audio_slot_wiring_in_platform_driver() {
    use voxid::engine::AudioGraph;
    use voxid::io::{AudioIoDriver, PlatformAudioIoDriver};

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "sys-audio".to_string(),
        name: "System Audio".to_string(),
        enabled: true,
        source_kind: InputSourceKind::SystemAudio,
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
        channel_mode: Default::default(),
        eq: Default::default(),
        mute_system_output: false,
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
        eq: Default::default(),
    });
    cfg.validate().expect("config should validate");

    let (_cmd_tx, cmd_rx) =
        voxid::engine::EngineCommandQueue::new(voxid::engine::DEFAULT_COMMAND_QUEUE_CAPACITY);
    let (wf_tx, _wf_rx) = voxid::ui_state::WaveformRing::new(64);
    let graph = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("graph");
    let mut driver = PlatformAudioIoDriver::new(128);
    common::isolate_driver(&mut driver);
    driver
        .start_with_config(graph, &cfg)
        .expect("driver should wire SystemAudio slot without panicking");
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while std::time::Instant::now() < deadline && driver.stats().callbacks_processed == 0 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(driver.stats().callbacks_processed > 0);
    let stopped = driver.stop().expect("driver stop");
    assert!(stopped.is_some());
}
