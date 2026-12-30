//! Tests for root ADR 0249: the shared memory code of the driver is the `voxid-shm` crate
//! (docs/adr/0249-split-shared-memory-crate-from-core.md).
//! I1 is tested in `crates/voxid-hal-driver/tests/adr0249_driver_dependencies.rs`.

use std::marker::PhantomData;

/// `version` of the manifest if it is written in it, not inherited from the workspace.
fn own_version(manifest: &str) -> Option<String> {
    let manifest: toml::Table = manifest.parse().expect("manifest must be TOML");
    manifest["package"]["version"].as_str().map(str::to_string)
}

#[test]
fn adr0249_i2_driver_crates_have_their_own_versions() {
    for (name, manifest) in [
        ("voxid-shm", include_str!("../../voxid-shm/Cargo.toml")),
        (
            "voxid-hal-driver",
            include_str!("../../voxid-hal-driver/Cargo.toml"),
        ),
    ] {
        let version = own_version(manifest).expect(name);
        let inherited = manifest.replace(
            &format!("version = \"{version}\""),
            "version.workspace = true",
        );
        assert_ne!(inherited, manifest, "{name}");
        assert_eq!(own_version(&inherited), None, "{name}");
    }
}

/// Compiles only when both arguments have the same type.
fn same_type<T: ?Sized>(_: PhantomData<T>, _: PhantomData<T>) {}

macro_rules! assert_same_types {
    ($($left:ty = $right:ty),* $(,)?) => {
        $(same_type(PhantomData::<$left>, PhantomData::<$right>);)*
    };
}

fn assert_shm_backend<T: voxid_shm::AudioBackend>() {}

fn assert_voxid_backend<T: voxid::backend::AudioBackend>() {
    assert_shm_backend::<T>();
}

#[test]
fn adr0249_i4_voxid_reexports_the_same_types_and_constants() {
    assert_same_types!(
        voxid::backend::DeviceId = voxid_shm::DeviceId,
        voxid::backend::DeviceDirection = voxid_shm::DeviceDirection,
        voxid::backend::DeviceLifecycleState = voxid_shm::DeviceLifecycleState,
        voxid::backend::AudioFormat = voxid_shm::AudioFormat,
        voxid::backend::VirtualDeviceSpec = voxid_shm::VirtualDeviceSpec,
        voxid::backend::BackendCapabilities = voxid_shm::BackendCapabilities,
        voxid::backend::AudioBackendError = voxid_shm::AudioBackendError,
        voxid::backend::RealtimeAudioSlice<'static> = voxid_shm::RealtimeAudioSlice<'static>,
        voxid::backend::MemoryAudioBackend = voxid_shm::MemoryAudioBackend,
        voxid::backend::memory::MemoryAudioBackend = voxid_shm::memory::MemoryAudioBackend,
        voxid::backend::SharedRingHeader = voxid_shm::SharedRingHeader,
        voxid::backend::SharedRing<'static> = voxid_shm::SharedRing<'static>,
        voxid::backend::OwnedSharedRing = voxid_shm::OwnedSharedRing,
        voxid::backend::ring::OwnedSharedRing = voxid_shm::ring::OwnedSharedRing,
        voxid::backend::ShmArenaHeader = voxid_shm::ShmArenaHeader,
        voxid::backend::ShmArenaLayout = voxid_shm::ShmArenaLayout,
        voxid::backend::ShmDeviceNameSlot = voxid_shm::ShmDeviceNameSlot,
        voxid::backend::ShmSlotRegion = voxid_shm::ShmSlotRegion,
        voxid::backend::shm::ShmSlotRegion = voxid_shm::shm::ShmSlotRegion,
    );
    #[cfg(unix)]
    assert_same_types!(
        voxid::backend::ShmArena = voxid_shm::ShmArena,
        voxid::backend::shm::ShmArena = voxid_shm::shm::ShmArena,
    );
    assert_voxid_backend::<voxid_shm::MemoryAudioBackend>();

    assert_eq!(
        (
            voxid::driver::SHM_PROTOCOL_VERSION,
            voxid::driver::DRIVER_BUNDLE_ID,
            voxid::backend::SAMPLE_RATE_HZ,
            voxid::backend::CHANNELS,
            voxid::backend::DEFAULT_MAX_INPUTS,
            voxid::backend::DEFAULT_MAX_OUTPUTS,
        ),
        (
            voxid_shm::SHM_PROTOCOL_VERSION,
            voxid_shm::DRIVER_BUNDLE_ID,
            voxid_shm::SAMPLE_RATE_HZ,
            voxid_shm::CHANNELS,
            voxid_shm::DEFAULT_MAX_INPUTS,
            voxid_shm::DEFAULT_MAX_OUTPUTS,
        )
    );
    assert_eq!(
        (
            voxid::backend::SHARED_RING_MAGIC,
            voxid::backend::SHARED_RING_VERSION,
            voxid::backend::SHM_ARENA_MAGIC,
            voxid::backend::SHM_ARENA_NAME,
            voxid::backend::SHM_FILE_FALLBACK_PATH,
            voxid::backend::SHM_HEADER_FLAG_WORLD_RW,
        ),
        (
            voxid_shm::SHARED_RING_MAGIC,
            voxid_shm::SHARED_RING_VERSION,
            voxid_shm::SHM_ARENA_MAGIC,
            voxid_shm::SHM_ARENA_NAME,
            voxid_shm::SHM_FILE_FALLBACK_PATH,
            voxid_shm::SHM_HEADER_FLAG_WORLD_RW,
        )
    );
    assert_eq!(
        (
            voxid::backend::SHM_ARENA_INPUT_SLOTS,
            voxid::backend::SHM_ARENA_OUTPUT_SLOTS,
            voxid::backend::SHM_ARENA_TOTAL_SLOTS,
            voxid::backend::SHM_SLOT_FRAMES,
            voxid::backend::SHM_DEVICE_NAME_MAX_BYTES,
        ),
        (
            voxid_shm::SHM_ARENA_INPUT_SLOTS,
            voxid_shm::SHM_ARENA_OUTPUT_SLOTS,
            voxid_shm::SHM_ARENA_TOTAL_SLOTS,
            voxid_shm::SHM_SLOT_FRAMES,
            voxid_shm::SHM_DEVICE_NAME_MAX_BYTES,
        )
    );
}
