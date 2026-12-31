//! Integration tests for ADR 0121: Windows and Linux virtual/physical audio device CI verification.

use std::path::Path;

#[cfg(target_os = "linux")]
#[test]
fn adr0121_i1_linux_headless_catalog_enumerates_virtual_sink_and_source() {
    use voxid::catalog::{AudioSourceCatalog, NativeAudioSourceCatalog};

    let mut catalog = NativeAudioSourceCatalog::new();
    let snapshot = catalog
        .snapshot()
        .expect("Linux NativeAudioSourceCatalog::snapshot() must not fail");

    assert!(snapshot.capabilities.supports_physical_inputs);
    assert!(snapshot.capabilities.supports_physical_outputs);
    assert!(
        !snapshot.physical_inputs.is_empty(),
        "expected at least one Linux audio input device (e.g. module-virtual-source), got none"
    );
    assert!(
        !snapshot.physical_outputs.is_empty(),
        "expected at least one Linux audio output device (e.g. module-null-sink), got none"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn adr0121_i2_windows_wasapi_catalog_enumerates_without_panic() {
    use voxid::catalog::{AudioSourceCatalog, NativeAudioSourceCatalog};

    let mut catalog = NativeAudioSourceCatalog::new();
    let snapshot = catalog
        .snapshot()
        .expect("Windows NativeAudioSourceCatalog::snapshot() must return Ok");

    assert!(snapshot.capabilities.supports_physical_inputs);
    assert!(snapshot.capabilities.supports_physical_outputs);
}

#[cfg(target_os = "windows")]
#[test]
fn adr0121_i3_windows_default_shm_runtime_sync() {
    use std::time::{Duration, Instant};

    use voxid::backend::{
        AudioBackend, DeviceDirection, DeviceId, SHM_DEVICE_NAME_MAX_BYTES,
        WindowsVirtualAudioBackend,
    };
    use voxid::config::{
        InputDevice, InputSoloMode, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
    };
    use voxid::edit::{self, DeviceKind};
    use voxid::engine::{AudioEngineRuntime, RuntimeMode};

    let (backend, warning) = WindowsVirtualAudioBackend::open_default();
    if backend.is_driver_attached() {
        assert!(
            warning.is_none(),
            "open_default() with attached driver should have no warning: {warning:?}"
        );
    } else {
        assert!(
            warning
                .as_deref()
                .is_some_and(|w| w.contains("not installed")),
            "open_default() without installed driver should report degraded in-memory mode: {warning:?}"
        );
    }

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice {
        id: "mic-default-shm".to_string(),
        name: "Default SHM Mic".to_string(),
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
        id: "out-default-shm".to_string(),
        name: "Default SHM Out".to_string(),
        enabled: true,
        target_kind: OutputTargetKind::Virtual,
        driver_device: None,
        gain_db: 0.0,
        mute: false,
        monitor: false,
        eq: Default::default(),
    });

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

    // Rename and disable input, then verify via runtime and a fresh default SHM reader.
    let mut next = edit::rename_device(
        &cfg,
        Some(DeviceKind::Input),
        "mic-default-shm",
        "Renamed Mic",
    )
    .unwrap();
    next = edit::rename_device(
        &next,
        Some(DeviceKind::Output),
        "out-default-shm",
        "Renamed Out",
    )
    .unwrap();
    next.inputs[0].enabled = false;
    runtime
        .reload_config_str(&toml::to_string(&next).unwrap())
        .unwrap();
    assert!(runtime.take_backend_warnings().is_empty());
    // An OFF reaches the device one second later (root ADR 0290).
    runtime.sync_virtual_toggles(Instant::now() + Duration::from_secs(1));
    assert!(runtime.take_backend_warnings().is_empty());

    let after = runtime.virtual_backend_devices();
    let in_dev = after.iter().find(|d| d.id == in_id).unwrap();
    let out_dev = after.iter().find(|d| d.id == out_id).unwrap();
    assert_eq!(in_dev.name, "Renamed Mic");
    assert!(!in_dev.enabled);
    assert_eq!(out_dev.name, "Renamed Out");
    assert!(out_dev.enabled);

    let (observer, obs_warn) = WindowsVirtualAudioBackend::open_default();
    if observer.is_driver_attached() {
        assert!(obs_warn.is_none());
        let (_, peer_alive_in, active_in, stored_in) = observer
            .read_slot_snapshot(DeviceDirection::Input, DeviceId(in_id.0))
            .unwrap();
        assert!(peer_alive_in);
        assert!(!active_in);
        assert_eq!(stored_in, "Renamed Mic");
        assert!(stored_in.len() <= SHM_DEVICE_NAME_MAX_BYTES);

        let (_, peer_alive_out, active_out, stored_out) = observer
            .read_slot_snapshot(DeviceDirection::Output, DeviceId(out_id.0))
            .unwrap();
        assert!(peer_alive_out);
        assert!(active_out);
        assert_eq!(stored_out, "Renamed Out");
    } else {
        assert!(
            obs_warn
                .as_deref()
                .is_some_and(|w| w.contains("not installed")),
            "expected not-installed warning when driver is absent: {obs_warn:?}"
        );
    }

    // Re-enable input and remove output.
    next.inputs[0].enabled = true;
    next.outputs.clear();
    runtime
        .reload_config_str(&toml::to_string(&next).unwrap())
        .unwrap();
    assert!(runtime.take_backend_warnings().is_empty());
    assert_eq!(runtime.virtual_backend_devices().len(), 1);
    assert!(runtime.virtual_backend_devices()[0].enabled);

    // ADR 0191 aligns Windows remove_device with macOS SHM semantics by setting present=false,
    // so read_slot_snapshot returns None for the removed output slot.
    assert!(
        observer
            .read_slot_snapshot(DeviceDirection::Output, DeviceId(out_id.0))
            .is_none()
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0121_i4_a1_a2_a4_ci_workflow_audio_verification_and_zero_skips() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let ci_path = root.join(".github/workflows/ci.yml");
    let ci_yml = std::fs::read_to_string(&ci_path).expect("ci.yml must exist");

    // Linux headless audio setup in build-and-test.
    assert!(ci_yml.contains("build-and-test:"));
    let packages = std::fs::read_to_string(root.join("scripts/ci-linux-packages.sh"))
        .expect("ci-linux-packages.sh must exist");
    assert!(packages.contains("pulseaudio"));
    let audio = std::fs::read_to_string(root.join("scripts/ci-headless-audio.sh"))
        .expect("ci-headless-audio.sh must exist");
    assert!(audio.contains("module-null-sink"));
    assert!(audio.contains("module-virtual-source"));
    assert!(ci_yml.contains("cargo test --workspace"));

    // Windows CI job.
    assert!(ci_yml.contains("windows-test:"));
    assert!(ci_yml.contains("runs-on: windows-latest"));
    assert!(ci_yml.contains("cargo test -p voxid -p voxid-cli"));

    // docs_only skip guard maintained.
    assert!(ci_yml.contains("needs.changes.outputs.docs_only != 'true'"));

    // Ensure ADR 0121 test files contain zero ignored tests.
    let voxid_test =
        std::fs::read_to_string(root.join("crates/voxid/tests/adr0121_audio_ci_verification.rs"))
            .expect("adr0121_audio_ci_verification.rs must exist");
    let cli_test = std::fs::read_to_string(
        root.join("crates/voxid-cli/tests/adr0121_cli_devices_discover.rs"),
    )
    .expect("adr0121_cli_devices_discover.rs must exist");

    let ignore_attr = concat!("#[", "ignore");
    assert!(!voxid_test.contains(ignore_attr));
    assert!(!cli_test.contains(ignore_attr));
}
