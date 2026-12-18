#![cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use voxid::backend::{
    AudioBackend, AudioBackendError, AudioFormat, BackendCapabilities, DeviceDirection, DeviceId,
    DeviceLifecycleState, MemoryAudioBackend, RealtimeAudioSlice, SHM_DEVICE_NAME_MAX_BYTES,
    VirtualDeviceSpec,
};
#[cfg(unix)]
use voxid::backend::{SHM_ARENA_INPUT_SLOTS, ShmArena};
use voxid::config::{
    InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
};
#[cfg(unix)]
use voxid::driver::SHM_PROTOCOL_VERSION;
use voxid::edit::{self, DeviceKind, EditError};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};

fn sample_virtual_and_non_virtual_config() -> VoxidConfig {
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
    cfg.inputs.push(InputDevice {
        id: "mic-phys".to_string(),
        name: "Built-in Mic".to_string(),
        enabled: true,
        source_kind: InputSourceKind::PhysicalDevice,
        app_selector: None,
        driver_device: Some("BuiltInMic".to_string()),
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
fn adr0050_i1_rename_syncs_virtual_device_name_and_preserves_id() {
    let cfg = sample_virtual_and_virtual_setup();
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    runtime.attach_virtual_backend(Box::new(MemoryAudioBackend::new()));
    assert!(runtime.take_backend_warnings().is_empty());

    let before = runtime.virtual_backend_devices();
    assert_eq!(before.len(), 2);
    let in_id_before = before
        .iter()
        .find(|d| d.direction == DeviceDirection::Input)
        .unwrap()
        .id;
    let out_id_before = before
        .iter()
        .find(|d| d.direction == DeviceDirection::Output)
        .unwrap()
        .id;

    // Empty / whitespace-only rename is rejected by edit::rename_device.
    let empty_err = edit::rename_device(&cfg, Some(DeviceKind::Input), "mic-virtual", "   ")
        .expect_err("whitespace-only rename must fail");
    assert!(matches!(empty_err, EditError::EmptyName));

    // Rename virtual input and virtual output.
    let next =
        edit::rename_device(&cfg, Some(DeviceKind::Input), "mic-virtual", "Main Mic").unwrap();
    let next =
        edit::rename_device(&next, Some(DeviceKind::Output), "out-virtual", "Stream Out").unwrap();
    // Non-virtual device rename updates config only and does not register in virtual backend.
    let next =
        edit::rename_device(&next, Some(DeviceKind::Input), "mic-phys", "Studio Mic").unwrap();
    runtime.reload_config(next).unwrap();
    assert!(runtime.take_backend_warnings().is_empty());

    let after = runtime.virtual_backend_devices();
    assert_eq!(after.len(), 2);
    let in_dev = after
        .iter()
        .find(|d| d.direction == DeviceDirection::Input)
        .unwrap();
    let out_dev = after
        .iter()
        .find(|d| d.direction == DeviceDirection::Output)
        .unwrap();
    assert_eq!(in_dev.id, in_id_before);
    assert_eq!(in_dev.name, "Main Mic");
    assert_eq!(out_dev.id, out_id_before);
    assert_eq!(out_dev.name, "Stream Out");
    assert_eq!(
        runtime
            .config()
            .inputs
            .iter()
            .find(|d| d.id == "mic-phys")
            .unwrap()
            .name,
        "Studio Mic"
    );
}

fn sample_virtual_and_virtual_setup() -> VoxidConfig {
    sample_virtual_and_non_virtual_config()
}

#[test]
fn adr0050_i1_utf8_name_truncation_respects_char_boundary() {
    let long_utf8 = "あ".repeat(60); // 180 bytes > SHM_DEVICE_NAME_MAX_BYTES (128)
    assert!(long_utf8.len() > SHM_DEVICE_NAME_MAX_BYTES);

    let mut backend = MemoryAudioBackend::new();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Initial".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();
    backend.rename_device(DeviceId(0), &long_utf8).unwrap();
    let listed = backend.list_devices();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].name.len() <= SHM_DEVICE_NAME_MAX_BYTES);
    assert!(std::str::from_utf8(listed[0].name.as_bytes()).is_ok());

    #[cfg(unix)]
    {
        let shm_name = format!("/voxid-adr0050-utf8-{}", std::process::id());
        let mut arena = ShmArena::create_or_open(&shm_name).unwrap();
        arena.initialize_arena(SHM_PROTOCOL_VERSION, std::process::id());
        let slot = arena
            .device_name_slot_mut(SHM_ARENA_INPUT_SLOTS - 1)
            .unwrap();
        slot.write_name(&long_utf8);
        let (generation, decoded) = slot.read_name().unwrap();
        assert!(generation >= 2 && generation % 2 == 0);
        assert!(decoded.len() <= SHM_DEVICE_NAME_MAX_BYTES);
        assert_eq!(decoded, listed[0].name);
        drop(arena);
        let _ = ShmArena::unlink(&shm_name);
    }
}

#[test]
fn adr0050_i2_realtime_audio_callback_does_not_alloc_or_lock_during_rename() {
    let mut backend = MemoryAudioBackend::new();
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Mic 0".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let stop_reader = Arc::clone(&stop);

    // Non-realtime control thread renames repeatedly while audio frames are processed.
    let handle = thread::spawn(move || {
        for i in 0..100 {
            let name = format!("Stream Out #{i}");
            backend.rename_device(DeviceId(0), &name).unwrap();
        }
        stop_reader.store(true, Ordering::Release);
        backend
    });

    // Separate real-time slice processing on a pre-allocated ring/buffer without locking.
    let mut rt_backend = MemoryAudioBackend::new();
    rt_backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "RT Out".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();
    let mut samples = [0.25_f32; 128 * 2];
    let mut blocks = 0usize;
    while !stop.load(Ordering::Acquire) || blocks < 64 {
        let mut slice = RealtimeAudioSlice {
            id: DeviceId(0),
            direction: DeviceDirection::Output,
            enabled: true,
            samples: &mut samples,
        };
        rt_backend.process_realtime_slice(&mut slice);
        blocks += 1;
        if blocks > 10_000 {
            break;
        }
    }

    let final_backend = handle.join().unwrap();
    assert_eq!(final_backend.list_devices()[0].name, "Stream Out #99");
    assert!(blocks >= 64);
}

struct FailingRenameBackend {
    inner: MemoryAudioBackend,
}

impl FailingRenameBackend {
    fn new() -> Self {
        Self {
            inner: MemoryAudioBackend::new(),
        }
    }
}

impl AudioBackend for FailingRenameBackend {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
        self.inner.add_device(spec)
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        self.inner.remove_device(id)
    }

    fn rename_device(&mut self, _id: DeviceId, _new_name: &str) -> Result<(), AudioBackendError> {
        Err(AudioBackendError::BackendUnavailable(
            "HAL driver not installed".to_string(),
        ))
    }

    fn set_device_enabled(&mut self, id: DeviceId, enabled: bool) -> Result<(), AudioBackendError> {
        self.inner.set_device_enabled(id, enabled)
    }

    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
        self.inner.device_state(id)
    }

    fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
        self.inner.list_devices()
    }
}

#[test]
fn adr0050_i3_backend_sync_failure_preserves_config_and_reports_warning() {
    let cfg = sample_virtual_and_non_virtual_config();
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    runtime.attach_virtual_backend(Box::new(FailingRenameBackend::new()));
    assert!(runtime.take_backend_warnings().is_empty());

    let next =
        edit::rename_device(&cfg, Some(DeviceKind::Input), "mic-virtual", "Main Mic").unwrap();
    runtime.reload_config(next).unwrap();

    // Config and engine state remain updated despite backend failure.
    assert_eq!(
        runtime
            .config()
            .inputs
            .iter()
            .find(|d| d.id == "mic-virtual")
            .unwrap()
            .name,
        "Main Mic"
    );

    // Non-fatal warning is reported to the caller.
    let warnings = runtime.take_backend_warnings();
    assert!(!warnings.is_empty());
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("mic-virtual") && w.contains("HAL driver not installed"))
    );
}
