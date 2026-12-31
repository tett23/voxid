use std::path::Path;

use std::time::{Duration, Instant};

use voxid::backend::{
    AudioBackend, AudioBackendError, BackendCapabilities, DeviceId, DeviceLifecycleState,
    MemoryAudioBackend, VirtualDeviceSpec,
};
use voxid::config::{InputDevice, InputSoloMode, InputSourceKind, VoxidConfig};
use voxid::engine::{AudioEngineRuntime, RuntimeMode};

struct FailingEnableBackend {
    inner: MemoryAudioBackend,
}

impl FailingEnableBackend {
    fn new() -> Self {
        Self {
            inner: MemoryAudioBackend::new(),
        }
    }
}

impl AudioBackend for FailingEnableBackend {
    fn capabilities(&self) -> BackendCapabilities {
        self.inner.capabilities()
    }

    fn add_device(&mut self, spec: VirtualDeviceSpec) -> Result<(), AudioBackendError> {
        self.inner.add_device(spec)
    }

    fn remove_device(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
        self.inner.remove_device(id)
    }

    fn rename_device(&mut self, id: DeviceId, new_name: &str) -> Result<(), AudioBackendError> {
        self.inner.rename_device(id, new_name)
    }

    fn set_device_enabled(
        &mut self,
        _id: DeviceId,
        _enabled: bool,
    ) -> Result<(), AudioBackendError> {
        Err(AudioBackendError::IpcError(
            "simulated set_device_enabled failure".to_string(),
        ))
    }

    fn device_state(&self, id: DeviceId) -> Result<DeviceLifecycleState, AudioBackendError> {
        self.inner.device_state(id)
    }

    fn list_devices(&self) -> Vec<VirtualDeviceSpec> {
        self.inner.list_devices()
    }
}

fn sample_virtual_input_config(enabled: bool) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "mic-virtual".to_string(),
        name: "Virtual Mic".to_string(),
        enabled,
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
    cfg
}

#[test]
fn adr0107_i2_runtime_syncs_virtual_device_enabled_state_and_warns_on_error() {
    let cfg = sample_virtual_input_config(true);
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    runtime.attach_virtual_backend(Box::new(MemoryAudioBackend::new()));
    assert!(runtime.take_backend_warnings().is_empty());
    assert!(runtime.virtual_backend_devices()[0].enabled);

    let mut disabled_cfg = cfg.clone();
    disabled_cfg.inputs[0].enabled = false;
    runtime
        .reload_config_str(&toml::to_string(&disabled_cfg).unwrap())
        .unwrap();
    // OFF reaches the backend after the bus has faded out (root ADR 0290).
    runtime.sync_virtual_toggles(Instant::now() + Duration::from_secs(1));
    assert!(runtime.take_backend_warnings().is_empty());
    assert!(!runtime.virtual_backend_devices()[0].enabled);

    // Failure in set_device_enabled must emit a warning and keep engine running.
    let mut fail_rt = AudioEngineRuntime::new_in_process(cfg, RuntimeMode::HeadlessDaemon).unwrap();
    fail_rt.attach_virtual_backend(Box::new(FailingEnableBackend::new()));
    assert!(fail_rt.take_backend_warnings().is_empty());

    fail_rt
        .reload_config_str(&toml::to_string(&disabled_cfg).unwrap())
        .unwrap();
    fail_rt.sync_virtual_toggles(Instant::now() + Duration::from_secs(1));
    let warnings = fail_rt.take_backend_warnings();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("OS enabled sync failed"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0107_a3_ci_workflow_validates_linux_and_windows_and_respects_docs_only() {
    let ci_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/ci.yml");
    let content = std::fs::read_to_string(&ci_path).expect("ci.yml must exist");

    assert!(content.contains("windows-test:"));
    assert!(content.contains("runs-on: windows-latest"));
    assert!(content.contains("cargo test -p voxid -p voxid-cli"));
    assert!(content.contains("needs.changes.outputs.docs_only != 'true'"));
    assert!(content.contains("windows-test"));
    assert!(content.contains("WINDOWS_TEST_RESULT"));
}
