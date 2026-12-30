//! Integration tests for root ADR 0191: Windows virtual audio driver ABI,
//! SID-restricted SDDL, protocol version checks, mock IOCTL bridge, silence fallback,
//! and terminal-free installer launcher.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::driver::inspect::{
    MockWindowsDriverProbe, MockWindowsElevationLauncher, WindowsDriverInstaller,
    build_windows_elevation_request, collect_status_with_windows_bridge, quote_windows_arg,
    resolve_windows_installer_path,
};
use voxid::driver::{
    BundleSearchContext, Compatibility, DriverBundleInfo, DriverBundleResolution,
    DriverInstallState, ElevationAction, ElevationLaunchOutcome, GuiDriverInstallOutcome,
    GuiDriverInstaller, GuiDriverUninstallOutcome, MicrophonePermission,
    MicrophonePermissionProvider, Platform, PreflightWarning, SHM_PROTOCOL_VERSION,
    SystemAudioPermission, SystemAudioPermissionProvider, WINDOWS_DRIVER_HELPER_NAME,
    WINDOWS_INSTALLER_MSI_NAME, evaluate_preflight, format_preflight_warning_for,
    format_preflight_warning_for_gui,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0191-core-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct DummyMic;
impl MicrophonePermissionProvider for DummyMic {
    fn authorization_status(&self) -> MicrophonePermission {
        MicrophonePermission::NotApplicable
    }
    fn request_access(&mut self) -> MicrophonePermission {
        MicrophonePermission::NotApplicable
    }
}

struct DummySysAudio;
impl SystemAudioPermissionProvider for DummySysAudio {
    fn authorization_status(&self) -> SystemAudioPermission {
        SystemAudioPermission::NotApplicable
    }
    fn request_access(&mut self) -> SystemAudioPermission {
        SystemAudioPermission::NotApplicable
    }
}

#[test]
fn adr0191_i6_a3_windows_driver_installer_handles_launch_cancel_and_missing() {
    let dir = temp_dir("installer");
    let spaced_dir = dir.join("Program Files (x86)").join(r#"Voxid "App""#);
    // Avoid literal `"` on Windows filesystems; test quote_windows_arg directly for quotes/backslashes.
    let quoted_escape = quote_windows_arg(r#"C:\Path With Spaces\sub\"quoted"\"#).unwrap();
    assert!(quoted_escape.starts_with('"') && quoted_escape.ends_with('"'));
    assert!(quoted_escape.contains(r#"\\\"quoted\"\\"#));
    assert!(quote_windows_arg("bad\0path").is_err());
    assert!(quote_windows_arg("bad\rpath").is_err());
    assert!(quote_windows_arg("bad\npath").is_err());
    let _ = spaced_dir;

    let missing_ctx = BundleSearchContext {
        env_override: Some(dir.join("does-not-exist.msi")),
        exe_path: Some(dir.join("voxid-gui.exe")),
        cwd: Some(dir.clone()),
    };
    assert!(matches!(
        resolve_windows_installer_path(&missing_ctx),
        DriverBundleResolution::NotFound { .. }
    ));

    // Missing MSI: install & uninstall return BundleMissing without calling launch_elevated.
    let mut installer = WindowsDriverInstaller::new(
        Box::new(MockWindowsElevationLauncher::default()),
        missing_ctx.clone(),
    );
    assert!(matches!(
        installer.install_driver(),
        GuiDriverInstallOutcome::BundleMissing { .. }
    ));
    assert!(matches!(
        installer.uninstall_driver(),
        GuiDriverUninstallOutcome::BundleMissing { .. }
    ));

    // Present MSI with spaces in path: verify Install, Update, Uninstall, and hide_window == true.
    let msi_dir = dir.join("Voxid Installer Dir");
    fs::create_dir_all(&msi_dir).unwrap();
    let msi_path = msi_dir.join(WINDOWS_INSTALLER_MSI_NAME);
    fs::write(&msi_path, b"msi-data").unwrap();

    let ctx = BundleSearchContext {
        env_override: None,
        exe_path: Some(msi_dir.join("voxid-gui.exe")),
        cwd: Some(msi_dir.clone()),
    };
    assert_eq!(
        resolve_windows_installer_path(&ctx),
        DriverBundleResolution::Found(msi_path.clone())
    );

    let install_req = build_windows_elevation_request(ElevationAction::Install, &msi_path).unwrap();
    assert!(install_req.hide_window);
    assert!(
        install_req
            .executable
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with("msiexec.exe")
    );
    assert!(install_req.arguments.starts_with("/i \""));
    assert!(install_req.arguments.contains("/passive /norestart"));

    let update_req = build_windows_elevation_request(ElevationAction::Update, &msi_path).unwrap();
    assert!(update_req.hide_window);
    assert!(update_req.arguments.starts_with("/i \""));

    let uninstall_req =
        build_windows_elevation_request(ElevationAction::Uninstall, &msi_path).unwrap();
    assert!(uninstall_req.hide_window);
    assert!(uninstall_req.arguments.starts_with("/i \""));
    assert!(uninstall_req.arguments.contains("REMOVE=DriverFeature"));
    assert!(uninstall_req.arguments.contains("/passive /norestart"));

    let uninstall_product_req =
        build_windows_elevation_request(ElevationAction::UninstallProduct, &msi_path).unwrap();
    assert!(uninstall_product_req.hide_window);
    assert!(uninstall_product_req.arguments.starts_with("/x \""));
    assert!(
        uninstall_product_req
            .arguments
            .contains("/passive /norestart")
    );

    // Helper fallback when MSI is absent.
    let helper_dir = dir.join("helper");
    fs::create_dir_all(&helper_dir).unwrap();
    let helper_path = helper_dir.join(WINDOWS_DRIVER_HELPER_NAME);
    fs::write(&helper_path, b"helper-bin").unwrap();
    let helper_ctx = BundleSearchContext {
        env_override: None,
        exe_path: Some(helper_dir.join("voxid-gui.exe")),
        cwd: Some(helper_dir.clone()),
    };
    assert_eq!(
        resolve_windows_installer_path(&helper_ctx),
        DriverBundleResolution::Found(helper_path.clone())
    );
    let helper_req =
        build_windows_elevation_request(ElevationAction::Uninstall, &helper_path).unwrap();
    assert_eq!(helper_req.executable, helper_path);
    assert_eq!(helper_req.arguments, "--uninstall");
    assert!(helper_req.hide_window);

    // UAC Cancelled (ERROR_CANCELLED = 1223) maps to Cancelled for install & uninstall.
    let mut cancelled_installer = WindowsDriverInstaller::new(
        Box::new(MockWindowsElevationLauncher {
            requests: Vec::new(),
            next_outcome: Some(ElevationLaunchOutcome::Cancelled),
        }),
        ctx.clone(),
    );
    assert_eq!(
        cancelled_installer.install_driver(),
        GuiDriverInstallOutcome::Cancelled
    );
    assert_eq!(
        cancelled_installer.uninstall_driver(),
        GuiDriverUninstallOutcome::Cancelled
    );

    // Succeeded maps to Installed / Uninstalled.
    let mut ok_installer =
        WindowsDriverInstaller::new(Box::new(MockWindowsElevationLauncher::default()), ctx);
    assert_eq!(
        ok_installer.install_driver(),
        GuiDriverInstallOutcome::Installed(msi_path)
    );
    assert_eq!(
        ok_installer.uninstall_driver(),
        GuiDriverUninstallOutcome::Uninstalled
    );
}

#[test]
fn adr0191_i3_a3_collect_status_with_windows_bridge_and_warning_copy() {
    let mismatch_probe = MockWindowsDriverProbe {
        state: DriverInstallState::Installed(DriverBundleInfo {
            path: PathBuf::from(WINDOWS_INSTALLER_MSI_NAME),
            bundle_id: "com.github.tett23.voxid.windows-driver".to_string(),
            version: "0.1.0".to_string(),
            protocol_version: SHM_PROTOCOL_VERSION - 1,
        }),
    };
    let status = collect_status_with_windows_bridge(
        Platform::Windows,
        std::path::Path::new(""),
        &DummyMic,
        &DummySysAudio,
        None,
        Some(&mismatch_probe),
    );
    assert_eq!(
        status.compatibility,
        Compatibility::ProtocolMismatch {
            driver: SHM_PROTOCOL_VERSION - 1,
            engine: SHM_PROTOCOL_VERSION,
        }
    );
    let report = evaluate_preflight(&status, &voxid::config::VoxidConfig::default());
    assert!(
        report
            .warnings
            .contains(&PreflightWarning::DriverProtocolMismatch {
                driver: SHM_PROTOCOL_VERSION - 1,
                engine: SHM_PROTOCOL_VERSION,
            })
    );

    for w in [
        PreflightWarning::DriverNotInstalled,
        PreflightWarning::DriverProtocolMismatch {
            driver: SHM_PROTOCOL_VERSION + 1,
            engine: SHM_PROTOCOL_VERSION,
        },
    ] {
        let cli = format_preflight_warning_for(Platform::Windows, &w);
        let gui = format_preflight_warning_for_gui(Platform::Windows, &w);
        assert!(!cli.contains("sudo ") && !cli.contains("Voxid.driver"));
        assert!(!gui.contains("sudo ") && !gui.contains("Voxid.driver"));
    }
}

#[cfg(target_os = "windows")]
mod windows_only {
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};

    use voxid::backend::windows::{
        MockWindowsDriverBridge, MockWindowsDriverBridgeState, VoxidDriverVersionInfo,
        WindowsVirtualAudioBackend, build_user_system_sddl,
    };
    use voxid::backend::{
        AudioBackend, AudioBackendError, AudioFormat, DeviceDirection, DeviceId,
        RealtimeAudioSlice, SHM_ARENA_INPUT_SLOTS, SHM_ARENA_OUTPUT_SLOTS,
        SHM_DEVICE_NAME_MAX_BYTES,
    };
    use voxid::driver::{
        Compatibility, DriverInstallState, SHM_PROTOCOL_VERSION, driver_install_state_from_version,
    };

    fn matching_version() -> VoxidDriverVersionInfo {
        VoxidDriverVersionInfo {
            protocol_version: SHM_PROTOCOL_VERSION,
            max_input_slots: SHM_ARENA_INPUT_SLOTS as u16,
            max_output_slots: SHM_ARENA_OUTPUT_SLOTS as u16,
            driver_major: 0,
            driver_minor: 1,
            driver_patch: 0,
            reserved: 0,
        }
    }

    #[test]
    fn adr0191_i2_a2_windows_shm_sddl_restricts_to_current_user_and_system() {
        assert!(matches!(
            build_user_system_sddl(""),
            Err(AudioBackendError::PermissionDenied(_))
        ));
        assert!(matches!(
            build_user_system_sddl("INVALID-SID"),
            Err(AudioBackendError::PermissionDenied(_))
        ));
        assert!(matches!(
            build_user_system_sddl("S-1-5-21-bad-1001"),
            Err(AudioBackendError::PermissionDenied(_))
        ));
        let sid = "S-1-5-21-123456789-987654321-111111111-1001";
        assert_eq!(
            build_user_system_sddl(sid).unwrap(),
            format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})")
        );

        let name = format!("Local\\voxid-adr0191-sddl-{}", std::process::id());
        let backend = WindowsVirtualAudioBackend::with_mapping_name(&name).unwrap();
        let arena = backend.shared_arena().expect("arena must be mapped");
        assert!(arena.sddl().starts_with("D:P(A;;GA;;;SY)(A;;GA;;;S-1-"));
        assert!(!arena.sddl().contains("WD"));
        assert!(!arena.sddl().contains("AU"));
    }

    #[test]
    fn adr0191_i3_a2_protocol_version_matches_shm_and_rejects_mismatch() {
        for bad_ver in [0, SHM_PROTOCOL_VERSION - 1, SHM_PROTOCOL_VERSION + 1] {
            let state = Arc::new(Mutex::new(MockWindowsDriverBridgeState {
                version_info: Some(VoxidDriverVersionInfo {
                    protocol_version: bad_ver,
                    ..matching_version()
                }),
                ..Default::default()
            }));
            let name = format!("Local\\voxid-adr0191-ver-{bad_ver}-{}", std::process::id());
            let backend = WindowsVirtualAudioBackend::with_mapping_name_and_bridge(
                &name,
                Box::new(MockWindowsDriverBridge::new(Arc::clone(&state))),
            )
            .unwrap();
            assert!(!backend.is_driver_attached());
            assert!(state.lock().unwrap().attached_requests.is_empty());
            let arena = backend.shared_arena().expect("arena mapped");
            assert_eq!(arena.header().protocol_version, SHM_PROTOCOL_VERSION);

            let install_state = driver_install_state_from_version(Some(&VoxidDriverVersionInfo {
                protocol_version: bad_ver,
                ..matching_version()
            }));
            assert_eq!(
                voxid::driver::compatibility_for(&install_state, SHM_PROTOCOL_VERSION),
                Compatibility::ProtocolMismatch {
                    driver: bad_ver,
                    engine: SHM_PROTOCOL_VERSION,
                }
            );
        }

        // Matching version attaches cleanly.
        let ok_state = Arc::new(Mutex::new(MockWindowsDriverBridgeState {
            version_info: Some(matching_version()),
            ..Default::default()
        }));
        let name = format!("Local\\voxid-adr0191-ver-ok-{}", std::process::id());
        let backend = WindowsVirtualAudioBackend::with_mapping_name_and_bridge(
            &name,
            Box::new(MockWindowsDriverBridge::new(Arc::clone(&ok_state))),
        )
        .unwrap();
        assert!(backend.is_driver_attached());
        let attached = ok_state.lock().unwrap().attached_requests.clone();
        assert_eq!(attached.len(), 1);
        assert_eq!(attached[0].protocol_version, SHM_PROTOCOL_VERSION);
        assert_eq!(attached[0].engine_pid, std::process::id());
        assert_ne!(attached[0].shm_handle, 0);
        assert!(matches!(
            driver_install_state_from_version(None),
            DriverInstallState::NotInstalled
        ));
    }

    #[test]
    fn adr0191_i4_a2_dynamic_device_sync_uses_ioctl_without_elevation() {
        let state = Arc::new(Mutex::new(MockWindowsDriverBridgeState {
            version_info: Some(matching_version()),
            ..Default::default()
        }));
        let name = format!("Local\\voxid-adr0191-ioctl-{}", std::process::id());
        let mut backend = WindowsVirtualAudioBackend::with_mapping_name_and_bridge(
            &name,
            Box::new(MockWindowsDriverBridge::new(Arc::clone(&state))),
        )
        .unwrap();
        assert!(backend.is_driver_attached());

        for i in 0..SHM_ARENA_INPUT_SLOTS {
            backend
                .add_device(voxid::backend::VirtualDeviceSpec {
                    id: DeviceId(i as u32),
                    name: format!("In {i}"),
                    direction: DeviceDirection::Input,
                    format: AudioFormat::stereo_48khz(256),
                    enabled: true,
                })
                .unwrap();
        }
        assert!(matches!(
            backend.add_device(voxid::backend::VirtualDeviceSpec {
                id: DeviceId(999),
                name: "Overflow In".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(256),
                enabled: true,
            }),
            Err(AudioBackendError::CapacityExceeded(DeviceDirection::Input))
        ));

        for i in 0..SHM_ARENA_OUTPUT_SLOTS {
            backend
                .add_device(voxid::backend::VirtualDeviceSpec {
                    id: DeviceId((SHM_ARENA_INPUT_SLOTS + i) as u32),
                    name: format!("Out {i}"),
                    direction: DeviceDirection::Output,
                    format: AudioFormat::stereo_48khz(256),
                    enabled: true,
                })
                .unwrap();
        }
        assert!(matches!(
            backend.add_device(voxid::backend::VirtualDeviceSpec {
                id: DeviceId(1000),
                name: "Overflow Out".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(256),
                enabled: true,
            }),
            Err(AudioBackendError::CapacityExceeded(DeviceDirection::Output))
        ));
        assert_eq!(backend.list_devices().len(), 64);
        assert_eq!(state.lock().unwrap().synced_devices.len(), 64);

        // Rename, toggle, and remove over IOCTL.
        backend.rename_device(DeviceId(0), "OBS Mic").unwrap();
        let renamed = state
            .lock()
            .unwrap()
            .synced_devices
            .last()
            .copied()
            .unwrap();
        let name_len = renamed.name_len as usize;
        assert!(name_len <= SHM_DEVICE_NAME_MAX_BYTES);
        assert_eq!(
            std::str::from_utf8(&renamed.name_utf8[..name_len]).unwrap(),
            "OBS Mic"
        );

        backend.set_device_enabled(DeviceId(0), false).unwrap();
        assert_eq!(state.lock().unwrap().enabled_requests.len(), 1);
        assert_eq!(state.lock().unwrap().enabled_requests[0].enabled, 0);

        backend.remove_device(DeviceId(0)).unwrap();
        assert_eq!(state.lock().unwrap().removed_devices.len(), 1);
        assert_eq!(backend.list_devices().len(), 63);
    }

    #[test]
    fn adr0191_i5_a2_peer_disconnect_or_detach_outputs_silence() {
        let state = Arc::new(Mutex::new(MockWindowsDriverBridgeState {
            version_info: Some(matching_version()),
            ..Default::default()
        }));
        let name = format!("Local\\voxid-adr0191-silence-{}", std::process::id());
        let mut backend = WindowsVirtualAudioBackend::with_mapping_name_and_bridge(
            &name,
            Box::new(MockWindowsDriverBridge::new(Arc::clone(&state))),
        )
        .unwrap();
        backend
            .add_device(voxid::backend::VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Win Mic".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(4),
                enabled: true,
            })
            .unwrap();

        let arena = backend.shared_arena().expect("arena mapped");

        // peer_alive == false -> silence.
        arena.header().peer_alive.store(false, Ordering::Release);
        let mut buf = [0.75_f32; 8];
        let mut slice = RealtimeAudioSlice {
            id: DeviceId(0),
            direction: DeviceDirection::Input,
            enabled: true,
            samples: &mut buf,
        };
        backend.process_audio_block(&mut slice);
        assert!(slice.samples.iter().all(|&s| s == 0.0_f32));
        arena.header().peer_alive.store(true, Ordering::Release);

        // Slot peer_alive == false -> silence.
        arena
            .slot(0)
            .unwrap()
            .header
            .peer_alive
            .store(false, Ordering::Release);
        buf.fill(0.5_f32);
        let mut slice = RealtimeAudioSlice {
            id: DeviceId(0),
            direction: DeviceDirection::Input,
            enabled: true,
            samples: &mut buf,
        };
        backend.process_audio_block(&mut slice);
        assert!(slice.samples.iter().all(|&s| s == 0.0_f32));
        arena
            .slot(0)
            .unwrap()
            .header
            .peer_alive
            .store(true, Ordering::Release);

        // Detach -> silence and detach_count incremented.
        backend.detach_driver().unwrap();
        assert!(!backend.is_driver_attached());
        assert_eq!(state.lock().unwrap().detach_count, 1);
        buf.fill(0.9_f32);
        let mut slice = RealtimeAudioSlice {
            id: DeviceId(0),
            direction: DeviceDirection::Input,
            enabled: true,
            samples: &mut buf,
        };
        backend.process_audio_block(&mut slice);
        assert!(slice.samples.iter().all(|&s| s == 0.0_f32));
    }

    /// The I/O driver uses `virtual_slot_map` as its routes, and the kernel driver uses the
    /// `slot_index` that the bridge gets.
    #[test]
    fn adr0288_i1_i2_bridge_gets_the_slots_of_the_routes() {
        use voxid::config::{
            InputDevice, InputSourceKind, OutputDevice, OutputTargetKind, VoxidConfig,
        };
        use voxid::engine::{AudioEngineRuntime, RuntimeMode, VirtualSlotTable};

        let config = |outputs: &[&str]| {
            let mut config = VoxidConfig::default();
            let mut input = InputDevice::new("in-1", "in-1");
            input.source_kind = InputSourceKind::Virtual;
            config.inputs.push(input);
            for id in outputs {
                let mut output = OutputDevice::new(*id, *id);
                output.target_kind = OutputTargetKind::Virtual;
                config.outputs.push(output);
            }
            config
        };
        let state = Arc::new(Mutex::new(MockWindowsDriverBridgeState {
            version_info: Some(matching_version()),
            ..Default::default()
        }));
        let backend = WindowsVirtualAudioBackend::with_mapping_name_and_bridge(
            format!("Local\\voxid-adr0288-{}", std::process::id()),
            Box::new(MockWindowsDriverBridge::new(Arc::clone(&state))),
        )
        .unwrap()
        .with_slots_from_device_ids();
        assert!(backend.is_driver_attached());
        let mut runtime = AudioEngineRuntime::new_in_process(
            config(&["out-3", "out-4"]),
            RuntimeMode::HeadlessDaemon,
        )
        .unwrap();
        runtime.attach_virtual_backend_with_slots(Box::new(backend), VirtualSlotTable::default());
        for outputs in [["out-3", "out-4"], ["out-4", "out-5"]] {
            runtime.reload_config(config(&outputs)).unwrap();
            assert_eq!(runtime.take_backend_warnings(), Vec::<String>::new());
            let routes = runtime.virtual_slot_map();
            assert_eq!(routes.len(), 3);
            let state = state.lock().unwrap();
            for ((_, id), slot) in &routes {
                let request = state
                    .synced_devices
                    .iter()
                    .rev()
                    .find(|request| {
                        &request.name_utf8[..request.name_len as usize] == id.as_bytes()
                    })
                    .expect("published");
                assert_eq!(request.slot_index as usize, *slot, "{id}");
            }
        }
        let output = |id: &str| (DeviceDirection::Output, id.to_string());
        let routes = runtime.virtual_slot_map();
        assert_eq!(routes[&output("out-4")], SHM_ARENA_INPUT_SLOTS + 1);
        assert_eq!(routes[&output("out-5")], SHM_ARENA_INPUT_SLOTS + 2);
    }
}
