// `attach_shm`, `sync_names_from_shm`, and `ShmArena` exist only on Unix.
#![cfg(unix)]

#[cfg(target_os = "macos")]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::process::Command;

use voxid::backend::{
    DeviceDirection, DeviceId, RealtimeAudioSlice, SHM_ARENA_MAGIC, ShmArena, shm_name_for_uid,
};
use voxid::driver::SHM_PROTOCOL_VERSION;
#[cfg(target_os = "macos")]
use voxid::driver::inspect::inspect_bundle;
use voxid_hal_driver::HalDriverState;

#[test]
fn adr0009_i7_a5_shm_name_length_and_protocol_mismatch_outputs_silence() {
    let max_uid_name = shm_name_for_uid(u32::MAX);
    assert!(
        max_uid_name.len() < 31,
        "macOS shm_open name `{max_uid_name}` must be < 31 bytes (got {})",
        max_uid_name.len()
    );
    assert!(max_uid_name.starts_with("/voxid-shm-"));

    // Create a user-owned temporary shm region with mismatched protocol version (999)
    let shm_name = format!("/voxid-test-{}-{}", std::process::id(), 1);
    assert!(shm_name.len() < 31);

    let mut arena = ShmArena::create_or_open(&shm_name).unwrap();
    arena.header_mut().magic = SHM_ARENA_MAGIC;
    arena.header_mut().protocol_version = 999;

    let mut driver = HalDriverState::new();
    let _ = driver.attach_shm(&shm_name, SHM_PROTOCOL_VERSION);

    let mut samples = [0.75_f32; 128 * 2];
    let mut slice = RealtimeAudioSlice {
        id: DeviceId(1),
        direction: DeviceDirection::Output,
        enabled: true,
        samples: &mut samples,
    };
    driver.process_io_block(&mut slice);
    assert!(
        slice.samples.iter().all(|&s| s == 0.0_f32),
        "protocol mismatch must output silence"
    );

    drop(arena);
    let _ = ShmArena::unlink(&shm_name);
}

#[test]
#[cfg(target_os = "macos")]
fn adr0009_a5_build_driver_bundle_script_produces_valid_info_plist() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();
    let script = repo_root.join("scripts/macos/build-driver-bundle.sh");
    assert!(script.is_file(), "missing {}", script.display());

    let out_dir = std::env::temp_dir().join(format!("voxid-bundle-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir).unwrap();

    let status = Command::new(&script)
        .arg("--out-dir")
        .arg(&out_dir)
        .arg("--profile")
        .arg("debug")
        .status()
        .expect("failed to execute build-driver-bundle.sh");
    assert!(status.success(), "build-driver-bundle.sh failed: {status}");

    let bundle_path = out_dir.join("Voxid.driver");
    let info = inspect_bundle(&bundle_path).expect("bundle Info.plist must be valid");
    assert_eq!(info.protocol_version, SHM_PROTOCOL_VERSION);

    // ADR 0113 A3: bundle must be ad-hoc signed with Info.plist bound.
    let verify_status = Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(&bundle_path)
        .status()
        .expect("failed to execute codesign --verify");
    assert!(
        verify_status.success(),
        "codesign --verify --deep --strict failed: {verify_status}"
    );

    let dv_out = Command::new("codesign")
        .args(["-dvvv"])
        .arg(&bundle_path)
        .output()
        .expect("failed to execute codesign -dvvv");
    assert!(dv_out.status.success(), "codesign -dvvv failed");
    let stderr = String::from_utf8_lossy(&dv_out.stderr);
    assert!(
        stderr.contains("Info.plist entries="),
        "Info.plist must be bound in codesign signature, got:\n{stderr}"
    );

    let _ = std::fs::remove_dir_all(&out_dir);
}
