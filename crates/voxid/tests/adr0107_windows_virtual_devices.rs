#![cfg(target_os = "windows")]

use std::time::{Duration, Instant};

use voxid::backend::{
    AudioBackend, AudioFormat, DeviceDirection, DeviceId, DeviceLifecycleState,
    SHM_DEVICE_NAME_MAX_BYTES, VirtualDeviceSpec, WindowsVirtualAudioBackend,
};
use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::edit::{self, DeviceKind};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};

fn sample_virtual_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "mic-virtual".to_string(),
        name: "Virtual Mic".to_string(),
        enabled: true,
        source_kind: InputSourceKind::Virtual,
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
        id: "out-virtual".to_string(),
        name: "Virtual Out".to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor: false,
        eq: Default::default(),
    });
    cfg
}

#[test]
fn adr0107_i1_i2_windows_backend_runtime_sync_add_rename_enable_remove() {
    let mapping_name = format!("Local\\voxid-adr0107-test-{}", std::process::id());
    let backend = WindowsVirtualAudioBackend::with_mapping_name(&mapping_name)
        .expect("named shared memory mapping must succeed");
    assert!(backend.is_driver_attached());

    let cfg = sample_virtual_config();
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    runtime.attach_virtual_backend(Box::new(backend));
    assert!(runtime.take_backend_warnings().is_empty());

    let before = runtime.virtual_backend_devices();
    assert_eq!(before.len(), 2);
    let in_id = before
        .iter()
        .find(|d| d.direction == DeviceDirection::Input)
        .unwrap()
        .id;
    let out_id = before
        .iter()
        .find(|d| d.direction == DeviceDirection::Output)
        .unwrap()
        .id;

    // Rename with a long multi-byte UTF-8 name exceeding 128 bytes and disable input.
    let long_utf8 = "あ".repeat(60); // 180 bytes
    let mut next =
        edit::rename_device(&cfg, Some(DeviceKind::Input), "mic-virtual", &long_utf8).unwrap();
    next = edit::rename_device(&next, Some(DeviceKind::Output), "out-virtual", "OBS Mix").unwrap();
    next.inputs[0].enabled = false;

    let toml_str = toml::to_string(&next).unwrap();
    runtime.reload_config_str(&toml_str).unwrap();
    assert!(runtime.take_backend_warnings().is_empty());
    // An OFF reaches the device one second later (root ADR 0290).
    runtime.sync_virtual_toggles(Instant::now() + Duration::from_secs(1));
    assert!(runtime.take_backend_warnings().is_empty());

    let after = runtime.virtual_backend_devices();
    assert_eq!(after.len(), 2);
    let in_dev = after.iter().find(|d| d.id == in_id).unwrap();
    let out_dev = after.iter().find(|d| d.id == out_id).unwrap();
    assert!(in_dev.name.len() <= SHM_DEVICE_NAME_MAX_BYTES);
    assert!(std::str::from_utf8(in_dev.name.as_bytes()).is_ok());
    assert!(!in_dev.enabled);
    assert_eq!(out_dev.name, "OBS Mix");
    assert!(out_dev.enabled);

    // Remove virtual output.
    next.outputs.clear();
    let toml_str = toml::to_string(&next).unwrap();
    runtime.reload_config_str(&toml_str).unwrap();
    assert!(runtime.take_backend_warnings().is_empty());
    assert_eq!(runtime.virtual_backend_devices().len(), 1);

    // Verify direct shared memory slot persistence on a dedicated mapping.
    let direct_name = format!("Local\\voxid-adr0107-direct-{}", std::process::id());
    let mut direct = WindowsVirtualAudioBackend::with_mapping_name(&direct_name).unwrap();
    direct
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: long_utf8,
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(256),
            enabled: true,
        })
        .unwrap();
    let (gen1, peer_alive, active, stored_name) = direct
        .read_slot_snapshot(DeviceDirection::Input, DeviceId(0))
        .unwrap();
    assert!(gen1 > 0);
    assert!(peer_alive);
    assert!(active);
    assert!(stored_name.len() <= SHM_DEVICE_NAME_MAX_BYTES);

    direct.set_device_enabled(DeviceId(0), false).unwrap();
    assert_eq!(
        direct.device_state(DeviceId(0)).unwrap(),
        DeviceLifecycleState::Disabled
    );
    let (_gen2, _peer_alive, active_after, _name) = direct
        .read_slot_snapshot(DeviceDirection::Input, DeviceId(0))
        .unwrap();
    assert!(!active_after);
}

#[test]
fn adr0107_i3_windows_backend_degrades_gracefully_without_driver() {
    let (mut backend, warning) = WindowsVirtualAudioBackend::open_default();
    assert!(!backend.is_driver_attached());
    assert!(
        warning.as_deref().unwrap_or("").contains("degraded"),
        "expected degraded warning, got {warning:?}"
    );

    let spec = VirtualDeviceSpec {
        id: DeviceId(0),
        name: "Degraded Win Mic".to_string(),
        direction: DeviceDirection::Input,
        format: AudioFormat::stereo_48khz(256),
        enabled: true,
    };
    backend.add_device(spec.clone()).unwrap();
    backend.rename_device(spec.id, "Renamed Win Mic").unwrap();
    backend.set_device_enabled(spec.id, false).unwrap();
    assert_eq!(
        backend.device_state(spec.id).unwrap(),
        DeviceLifecycleState::Disabled
    );
    backend.remove_device(spec.id).unwrap();
    assert!(backend.list_devices().is_empty());
}
