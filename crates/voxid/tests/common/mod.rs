//! Shared helpers that keep tests away from the shared memory of a running Voxid.

#![allow(dead_code)]

/// An initialized arena of its own for one driver or processor. Its file is already removed.
#[cfg(unix)]
fn private_arena() -> std::sync::Arc<voxid::backend::ShmArena> {
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "voxid-private-arena-{}-{}.shm",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&path);
    let arena = voxid::backend::MacOsShmAudioBackend::open_file(&path)
        .expect("private arena")
        .shared_arena();
    std::fs::remove_file(&path).expect("remove the private arena file");
    arena
}

/// Makes `driver` exchange virtual device audio through an arena of its own instead of
/// `/voxid-shm-v1`. Call it before starting the driver.
#[cfg(not(target_arch = "wasm32"))]
pub fn isolate_driver(driver: &mut voxid::io::PlatformAudioIoDriver) {
    #[cfg(unix)]
    driver.set_virtual_shm_arena(private_arena());
    #[cfg(not(unix))]
    let _ = driver;
}

/// The same as [`isolate_driver`] for a processor. Call it before processing audio.
pub fn isolate_processor(
    processor: &mut voxid::io::DirectCallbackProcessor,
    config: &voxid::config::VoxidConfig,
) {
    #[cfg(unix)]
    processor.set_virtual_shm_arena(
        private_arena(),
        &voxid::engine::VirtualSlotTable::default().assign(config),
        config,
    );
    #[cfg(not(unix))]
    let _ = (processor, config);
}
