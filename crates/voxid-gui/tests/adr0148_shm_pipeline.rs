//! Integration tests for ADR 0148: `voxid-gui` production SHM routing under `$TMPDIR`.

#![cfg(target_os = "macos")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::backend::MacOsShmAudioBackend;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("voxid-{label}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0148_i1_a1_gui_bridge_tmpdir_runtime_uses_canonical_shm_unless_test_env_set() {
    let root = temp_dir("adr0148-gui-root");
    let runtime_dir = std::env::temp_dir().join(format!("voxid-501-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&runtime_dir);
    std::fs::create_dir_all(&runtime_dir).unwrap();

    let cfg_path = root.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Virtual Mic 1"));
    cfg.outputs
        .push(OutputDevice::new("stream", "Virtual Out 1"));
    fs::save_config(&cfg_path, &cfg).unwrap();

    let isolated_shm = root.join("isolated-test.shm");
    // SAFETY: This integration test runs in its own binary without concurrent env mutations.
    unsafe {
        std::env::set_var("VOXID_TEST_SHM_FILE", &isolated_shm);
    }

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, runtime_dir.clone()).unwrap();

    // SAFETY: Restoring process environment immediately after startup.
    unsafe {
        std::env::remove_var("VOXID_TEST_SHM_FILE");
    }

    assert!(
        isolated_shm.exists(),
        "VOXID_TEST_SHM_FILE must isolate SHM to the configured test path"
    );
    assert!(
        !runtime_dir.join("voxid-shm-v1").exists(),
        "runtime_dir under $TMPDIR must not create <runtime_dir>/voxid-shm-v1"
    );

    let snapshot =
        MacOsShmAudioBackend::inspect_file(&isolated_shm).expect("inspect isolated SHM file");
    assert!(snapshot.header_valid, "SHM header must be valid");
    assert!(snapshot.peer_alive, "SHM peer_alive must be true");
    assert!(
        !snapshot.devices.is_empty(),
        "virtual devices from config must be registered in SHM"
    );

    bridge.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&runtime_dir);
    let _ = std::fs::remove_dir_all(&root);
}
