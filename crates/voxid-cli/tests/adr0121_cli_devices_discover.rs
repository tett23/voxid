//! CLI integration tests for ADR 0121 (`voxid devices discover` and `--json`).

mod common;

use common::{isolated_voxid, shared_root};

#[test]
fn adr0121_a3_cli_devices_discover_reports_os_and_virtual_devices() {
    let help_out = isolated_voxid(&shared_root())
        .args(["devices", "discover", "--help"])
        .output()
        .expect("voxid devices discover --help must execute");
    assert!(
        help_out.status.success(),
        "help failed: {}",
        String::from_utf8_lossy(&help_out.stderr)
    );
    let help_stdout = String::from_utf8(help_out.stdout)
        .unwrap()
        .replace("Usage: voxid.exe ", "Usage: voxid ");
    assert!(help_stdout.contains("Usage: voxid devices discover [OPTIONS]"));
    assert!(help_stdout.contains("--json"));

    let shm_file =
        std::env::temp_dir().join(format!("voxid-adr0121-discover-{}.shm", std::process::id()));
    let plain_out = isolated_voxid(&shared_root())
        .env("VOXID_TEST_SHM_FILE", &shm_file)
        .args(["devices", "discover"])
        .output()
        .expect("voxid devices discover must execute");
    assert!(
        plain_out.status.success(),
        "discover failed: {}",
        String::from_utf8_lossy(&plain_out.stderr)
    );
    let plain_stdout = String::from_utf8(plain_out.stdout).unwrap();
    assert!(plain_stdout.contains("capabilities\t"));
    assert!(plain_stdout.contains("virtual_backend\t"));

    let json_out = isolated_voxid(&shared_root())
        .env("VOXID_TEST_SHM_FILE", &shm_file)
        .args(["devices", "discover", "--json"])
        .output()
        .expect("voxid devices discover --json must execute");
    assert!(
        json_out.status.success(),
        "discover --json failed: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("discover --json must emit valid JSON");
    assert!(parsed.get("catalog").is_some());
    assert!(parsed["catalog"].get("capabilities").is_some());
    assert!(parsed["catalog"].get("physical_inputs").is_some());
    assert!(parsed["catalog"].get("physical_outputs").is_some());
    assert!(parsed.get("virtual_backend").is_some());
    let _ = std::fs::remove_file(&shm_file);
    assert!(parsed["virtual_backend"].get("backend").is_some());
    assert!(parsed["virtual_backend"].get("driver_attached").is_some());
    assert!(parsed["virtual_backend"].get("devices").is_some());

    #[cfg(target_os = "linux")]
    {
        assert!(
            !parsed["catalog"]["physical_inputs"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(
            !parsed["catalog"]["physical_outputs"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(target_os = "windows")]
    {
        assert_eq!(
            parsed["catalog"]["capabilities"]["supports_physical_inputs"],
            true
        );
        assert_eq!(
            parsed["catalog"]["capabilities"]["supports_physical_outputs"],
            true
        );
        assert_eq!(parsed["virtual_backend"]["backend"], "windows-shm");
        if parsed["virtual_backend"]["driver_attached"] != true {
            assert!(parsed["virtual_backend"]["warning"].is_string());
        }
    }
}

#[cfg(target_os = "macos")]
fn create_dummy_hal_bundle(hal_dir: &std::path::Path) {
    use voxid::driver::{DRIVER_BUNDLE_ID, DRIVER_BUNDLE_NAME, SHM_PROTOCOL_VERSION};

    let bundle = hal_dir.join(DRIVER_BUNDLE_NAME);
    std::fs::create_dir_all(bundle.join("Contents").join("MacOS")).unwrap();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>{DRIVER_BUNDLE_ID}</string>
<key>CFBundleExecutable</key><string>Voxid</string>
<key>CFBundleShortVersionString</key><string>0.1.0</string>
<key>VoxidShmProtocolVersion</key><integer>{SHM_PROTOCOL_VERSION}</integer>
</dict></plist>"#
    );
    std::fs::write(bundle.join("Contents").join("Info.plist"), plist).unwrap();
    std::fs::write(bundle.join("Contents").join("MacOS").join("Voxid"), b"bin").unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn adr0148_i2_a2_cli_devices_discover_preserves_live_shm_and_reports_devices() {
    use voxid::backend::{
        AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend,
        VirtualDeviceSpec,
    };

    let root = std::env::temp_dir().join(format!("voxid-adr0148-discover-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let hal_dir = root.join("hal");
    create_dummy_hal_bundle(&hal_dir);

    // Boundary check: live SHM with 0 devices preserves peer_alive == true and returns empty devices.
    let empty_shm_file = root.join("empty-live.shm");
    let empty_backend =
        MacOsShmAudioBackend::open_file(&empty_shm_file).expect("open empty live SHM");
    let empty_json_out = isolated_voxid(&shared_root())
        .env("VOXID_TEST_SHM_FILE", &empty_shm_file)
        .env("VOXID_HAL_DIR", &hal_dir)
        .args(["devices", "discover", "--json"])
        .output()
        .expect("voxid devices discover --json (empty SHM) must execute");
    assert!(
        empty_json_out.status.success(),
        "empty SHM discover --json failed: {}",
        String::from_utf8_lossy(&empty_json_out.stderr)
    );
    let empty_parsed: serde_json::Value =
        serde_json::from_slice(&empty_json_out.stdout).expect("valid JSON");
    assert_eq!(empty_parsed["virtual_backend"]["driver_attached"], true);
    assert_eq!(
        empty_parsed["virtual_backend"]["devices"]
            .as_array()
            .expect("devices array")
            .len(),
        0
    );
    let empty_after =
        MacOsShmAudioBackend::inspect_file(&empty_shm_file).expect("re-inspect empty SHM");
    assert!(
        empty_after.peer_alive,
        "discover must preserve peer_alive on empty live SHM"
    );
    drop(empty_backend);

    // Main check: live SHM with registered virtual device preserves peer_alive and all slots.
    let shm_file = root.join("live-devices.shm");
    let mut backend = MacOsShmAudioBackend::open_file(&shm_file).expect("open live SHM");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Virtual Out 1".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(512),
            enabled: true,
        })
        .expect("add Virtual Out 1");

    let plain_out = isolated_voxid(&shared_root())
        .env("VOXID_TEST_SHM_FILE", &shm_file)
        .env("VOXID_HAL_DIR", &hal_dir)
        .args(["devices", "discover"])
        .output()
        .expect("voxid devices discover must execute");
    assert!(
        plain_out.status.success(),
        "discover failed: {}",
        String::from_utf8_lossy(&plain_out.stderr)
    );

    let json_out = isolated_voxid(&shared_root())
        .env("VOXID_TEST_SHM_FILE", &shm_file)
        .env("VOXID_HAL_DIR", &hal_dir)
        .args(["devices", "discover", "--json"])
        .output()
        .expect("voxid devices discover --json must execute");
    assert!(
        json_out.status.success(),
        "discover --json failed: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );

    let parsed: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("discover --json must emit valid JSON");
    assert_eq!(parsed["virtual_backend"]["backend"], "macos-shm");
    assert_eq!(parsed["virtual_backend"]["driver_attached"], true);
    let devices = parsed["virtual_backend"]["devices"]
        .as_array()
        .expect("virtual_backend.devices must be an array");
    assert!(
        !devices.is_empty(),
        "virtual_backend.devices must contain at least 1 device"
    );
    assert!(
        devices.iter().any(|d| d["name"] == "Virtual Out 1"),
        "Virtual Out 1 must be reported in virtual_backend.devices: {devices:?}"
    );

    let after = MacOsShmAudioBackend::inspect_file(&shm_file).expect("re-inspect live SHM");
    assert!(after.header_valid, "SHM header_valid must remain true");
    assert!(after.peer_alive, "SHM peer_alive must remain true");
    assert_eq!(
        after.devices.len(),
        1,
        "all registered SHM slots must remain intact"
    );
    assert_eq!(after.devices[0].name, "Virtual Out 1");
    assert_eq!(backend.list_devices().len(), 1);

    drop(backend);
    let _ = std::fs::remove_dir_all(&root);
}
