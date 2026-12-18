//! CLI integration tests for ADR 0146 (read-only `voxid devices discover` on macOS).
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;

use voxid::backend::shm::{MacOsShmAudioBackend, ShmArena};
use voxid::backend::{AudioBackend, AudioFormat, DeviceDirection, DeviceId, VirtualDeviceSpec};
use voxid::driver::{DRIVER_BUNDLE_ID, DRIVER_BUNDLE_NAME, SHM_PROTOCOL_VERSION};

const BIN: &str = env!("CARGO_BIN_EXE_voxid");

struct TempTestDir(PathBuf);

impl TempTestDir {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("voxid-adr0146-cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_dummy_driver_bundle(hal_dir: &Path, protocol_version: u32) {
    let contents = hal_dir.join(DRIVER_BUNDLE_NAME).join("Contents");
    let macos = contents.join("MacOS");
    std::fs::create_dir_all(&macos).expect("create bundle dirs");
    std::fs::write(macos.join("Voxid"), b"dummy-binary").expect("write dummy binary");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>{DRIVER_BUNDLE_ID}</string>
    <key>CFBundleExecutable</key>
    <string>Voxid</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>VoxidShmProtocolVersion</key>
    <integer>{protocol_version}</integer>
</dict>
</plist>
"#
    );
    std::fs::write(contents.join("Info.plist"), plist).expect("write Info.plist");
}

fn run_discover_json(shm_file: &Path, hal_dir: &Path) -> serde_json::Value {
    let out = Command::new(BIN)
        .env("VOXID_TEST_SHM_FILE", shm_file)
        .env("VOXID_HAL_DIR", hal_dir)
        .args(["devices", "discover", "--json"])
        .output()
        .expect("voxid devices discover --json must execute");
    assert!(
        out.status.success(),
        "discover --json failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("discover --json must emit valid JSON")
}

#[test]
fn adr0146_i1_i2_i4_a2_discover_preserves_shm_and_reports_attached_when_bundle_and_shm_valid() {
    let dir = TempTestDir::new("i1-i2-i4");
    let shm_file = dir.path().join("arena.shm");
    let hal_dir = dir.path().join("hal");
    std::fs::create_dir_all(&hal_dir).expect("create hal_dir");
    create_dummy_driver_bundle(&hal_dir, SHM_PROTOCOL_VERSION);

    let mut backend = MacOsShmAudioBackend::open_file(&shm_file).expect("open_file");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "Virtual Input".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add input");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(2),
            name: "Virtual Output".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: false,
        })
        .expect("add output");

    let parsed = run_discover_json(&shm_file, &hal_dir);
    let vb = &parsed["virtual_backend"];
    assert_eq!(vb["backend"], "macos-shm");
    assert_eq!(vb["driver_attached"], true);
    assert!(vb["warning"].is_null());

    let devices = vb["devices"].as_array().expect("devices array");
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0]["name"], "Virtual Input");
    assert_eq!(devices[0]["direction"], "input");
    assert_eq!(devices[0]["enabled"], true);
    assert_eq!(devices[1]["name"], "Virtual Output");
    assert_eq!(devices[1]["direction"], "output");
    assert_eq!(devices[1]["enabled"], false);

    assert!(
        backend.arena().header().peer_alive.load(Ordering::Acquire),
        "peer_alive must remain true after discover"
    );
    assert!(
        backend
            .arena()
            .slot(0)
            .expect("slot 0")
            .header
            .active
            .load(Ordering::Acquire),
        "slot 0 active must remain true after discover"
    );
}

#[test]
fn adr0146_i3_i4_a2_discover_reports_detached_when_bundle_missing_or_peer_dead() {
    let dir = TempTestDir::new("i3-i4");
    let shm_file = dir.path().join("arena.shm");
    let missing_hal_dir = dir.path().join("hal-missing");
    std::fs::create_dir_all(&missing_hal_dir).expect("create missing_hal_dir");

    let mut backend = MacOsShmAudioBackend::open_file(&shm_file).expect("open_file");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "Live Mic".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add input");

    // Case 1: bundle missing
    let missing_bundle = run_discover_json(&shm_file, &missing_hal_dir);
    assert_eq!(missing_bundle["virtual_backend"]["driver_attached"], false);
    assert!(
        missing_bundle["virtual_backend"]["warning"]
            .as_str()
            .is_some_and(|w| !w.is_empty()),
        "warning must explain missing bundle"
    );

    // Case 2: bundle protocol mismatch
    let mismatch_hal_dir = dir.path().join("hal-mismatch");
    std::fs::create_dir_all(&mismatch_hal_dir).expect("create mismatch_hal_dir");
    create_dummy_driver_bundle(&mismatch_hal_dir, SHM_PROTOCOL_VERSION + 1);
    let mismatch = run_discover_json(&shm_file, &mismatch_hal_dir);
    assert_eq!(mismatch["virtual_backend"]["driver_attached"], false);
    assert!(
        mismatch["virtual_backend"]["warning"]
            .as_str()
            .is_some_and(|w| !w.is_empty()),
        "warning must explain protocol mismatch"
    );

    // Case 3: peer_alive == false with valid bundle
    drop(backend);
    let valid_hal_dir = dir.path().join("hal-valid");
    std::fs::create_dir_all(&valid_hal_dir).expect("create valid_hal_dir");
    create_dummy_driver_bundle(&valid_hal_dir, SHM_PROTOCOL_VERSION);

    let mut arena = ShmArena::open_existing_file(&shm_file).expect("open_existing_file");
    arena
        .header_mut()
        .peer_alive
        .store(false, Ordering::Release);
    let dead = run_discover_json(&shm_file, &valid_hal_dir);
    assert_eq!(dead["virtual_backend"]["driver_attached"], false);
    assert_eq!(
        dead["virtual_backend"]["devices"]
            .as_array()
            .expect("devices")
            .len(),
        0
    );
    assert!(
        dead["virtual_backend"]["warning"]
            .as_str()
            .is_some_and(|w| !w.is_empty()),
        "warning must explain peer_alive == false"
    );
}

#[test]
fn adr0146_i5_a2_a3_discover_succeeds_with_warning_when_shm_missing() {
    let dir = TempTestDir::new("i5");
    let missing_shm = dir.path().join("does-not-exist.shm");
    let hal_dir = dir.path().join("hal");
    std::fs::create_dir_all(&hal_dir).expect("create hal_dir");
    create_dummy_driver_bundle(&hal_dir, SHM_PROTOCOL_VERSION);

    let parsed = run_discover_json(&missing_shm, &hal_dir);
    let vb = &parsed["virtual_backend"];
    assert_eq!(vb["backend"], "macos-shm");
    assert_eq!(vb["driver_attached"], false);
    assert_eq!(vb["devices"].as_array().expect("devices").len(), 0);
    assert!(
        vb["warning"].as_str().is_some_and(|w| !w.is_empty()),
        "warning must be non-empty when shm is missing"
    );
}
