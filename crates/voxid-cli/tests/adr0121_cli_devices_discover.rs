//! CLI integration tests for ADR 0121 (`voxid devices discover` and `--json`).

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_voxid");

#[test]
fn adr0121_a3_cli_devices_discover_reports_os_and_virtual_devices() {
    let help_out = Command::new(BIN)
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
    let plain_out = Command::new(BIN)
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

    let json_out = Command::new(BIN)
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
