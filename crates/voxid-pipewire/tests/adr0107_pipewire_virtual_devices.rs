#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use voxid::backend::{AudioBackend, DeviceDirection, DeviceLifecycleState};
use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
};
use voxid::driver::inspect::PipeWireStatus;
use voxid::edit::{self, DeviceKind};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};
use voxid_pipewire::linux::PipeWireBackend;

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
fn adr0107_i1_i2_pipewire_runtime_sync_add_rename_enable_remove() {
    let cfg = sample_virtual_config();
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    runtime.attach_virtual_backend(Box::new(PipeWireBackend::new()));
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

    // Rename virtual input and output.
    let mut next =
        edit::rename_device(&cfg, Some(DeviceKind::Input), "mic-virtual", "OBS Mic").unwrap();
    next = edit::rename_device(&next, Some(DeviceKind::Output), "out-virtual", "OBS Mix").unwrap();
    // Disable virtual input and verify enabled state syncs via set_device_enabled.
    next.inputs[0].enabled = false;

    let toml_str = toml::to_string(&next).unwrap();
    runtime.reload_config_str(&toml_str).unwrap();
    assert!(runtime.take_backend_warnings().is_empty());
    // An OFF reaches the device one second later (root ADR 0290).
    runtime.sync_virtual_toggles(Instant::now() + Duration::from_secs(1));
    assert!(runtime.take_backend_warnings().is_empty());

    let after_rename = runtime.virtual_backend_devices();
    assert_eq!(after_rename.len(), 2);
    let in_dev = after_rename.iter().find(|d| d.id == in_id).unwrap();
    let out_dev = after_rename.iter().find(|d| d.id == out_id).unwrap();
    assert_eq!(in_dev.name, "OBS Mic");
    assert!(!in_dev.enabled);
    assert_eq!(out_dev.name, "OBS Mix");
    assert!(out_dev.enabled);

    // Re-enable virtual input and remove virtual output.
    next.inputs[0].enabled = true;
    next.outputs.clear();
    let toml_str = toml::to_string(&next).unwrap();
    runtime.reload_config_str(&toml_str).unwrap();
    assert!(runtime.take_backend_warnings().is_empty());

    let after_remove = runtime.virtual_backend_devices();
    assert_eq!(after_remove.len(), 1);
    assert_eq!(after_remove[0].id, in_id);
    assert!(after_remove[0].enabled);

    // Verify direct PipeWireBackend node_properties and set_device_enabled consistency.
    let mut pw = PipeWireBackend::new();
    pw.add_device(voxid::backend::VirtualDeviceSpec {
        id: in_id,
        name: "OBS Mic".to_string(),
        direction: DeviceDirection::Input,
        format: voxid::backend::AudioFormat::stereo_48khz(256),
        enabled: true,
    })
    .unwrap();
    let props = pw.node_properties(in_id).unwrap();
    assert_eq!(props.media_class, "Audio/Sink");
    assert_eq!(props.node_description, "OBS Mic");
    assert!(props.enabled);

    pw.set_device_enabled(in_id, false).unwrap();
    assert_eq!(
        pw.device_state(in_id).unwrap(),
        DeviceLifecycleState::Disabled
    );
    assert!(!pw.node_properties(in_id).unwrap().enabled);
}

#[test]
fn adr0107_i3_pipewire_degrades_gracefully_without_daemon() {
    let (mut backend, warning) = PipeWireBackend::from_probe(Some(PipeWireStatus::Unreachable {
        reason: "no pipewire socket".to_string(),
    }));
    assert!(!backend.is_daemon_connected());
    assert!(
        warning.as_deref().unwrap_or("").contains("degraded"),
        "expected degraded warning, got {warning:?}"
    );

    // `open_default()` must also never panic regardless of host daemon state.
    let (mut default_backend, _default_warning) = PipeWireBackend::open_default();
    let spec = voxid::backend::VirtualDeviceSpec {
        id: voxid::backend::DeviceId(0),
        name: "Degraded Mic".to_string(),
        direction: DeviceDirection::Input,
        format: voxid::backend::AudioFormat::stereo_48khz(256),
        enabled: true,
    };
    backend.add_device(spec.clone()).unwrap();
    backend.rename_device(spec.id, "Renamed Mic").unwrap();
    backend.set_device_enabled(spec.id, false).unwrap();
    assert_eq!(backend.list_devices().len(), 1);
    backend.remove_device(spec.id).unwrap();
    assert!(backend.list_devices().is_empty());

    default_backend.add_device(spec.clone()).unwrap();
    assert_eq!(default_backend.list_devices().len(), 1);
}
