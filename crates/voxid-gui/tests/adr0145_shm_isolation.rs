#![cfg(target_os = "macos")]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::backend::MacOsShmAudioBackend;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs;
use voxid::io::PlatformAudioIoDriver;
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
fn adr0145_a2_integration_shared_arena_and_isolated_startup_for_test() {
    let dir = temp_dir("adr0145-integ");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("runtime");

    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    fs::save_config(&cfg_path, &cfg).unwrap();

    // Verify MacOsShmAudioBackend::shared_arena() shares the same Arc<ShmArena> with PlatformAudioIoDriver.
    let direct_shm = dir.join("direct-shm");
    let backend = MacOsShmAudioBackend::open_file(&direct_shm).unwrap();
    let arena = backend.shared_arena();
    let mut driver = PlatformAudioIoDriver::new(256);
    driver.set_virtual_shm_arena(Arc::clone(&arena));
    assert!(Arc::ptr_eq(
        &arena,
        driver
            .virtual_shm_arena()
            .expect("io_driver must retain virtual_shm_arena")
    ));
    drop(driver);
    drop(backend);

    // Verify startup_for_test isolates SHM under runtime_dir/voxid-shm-v1 even without cfg(test).
    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir.clone()).unwrap();
    assert!(
        rt_dir.join("voxid-shm-v1").exists(),
        "startup_for_test must create isolated SHM under runtime_dir"
    );
    bridge.shutdown().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
