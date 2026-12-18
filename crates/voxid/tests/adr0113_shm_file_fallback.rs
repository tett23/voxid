//! Integration tests for ADR 0113: file-backed SHM fallback (I5).

#[cfg(unix)]
#[test]
fn adr0113_i5_shm_file_fallback_reads_writes_and_sets_permissions() {
    use std::os::unix::fs::PermissionsExt;
    use voxid::backend::{
        AudioBackend, AudioFormat, DeviceDirection, DeviceId, MacOsShmAudioBackend,
        SHM_ARENA_MAGIC, SHM_FILE_FALLBACK_PATH, ShmArena, VirtualDeviceSpec,
    };
    use voxid::driver::SHM_PROTOCOL_VERSION;

    assert_eq!(
        SHM_FILE_FALLBACK_PATH,
        "/Library/Preferences/Audio/Data/voxid-shm-v1"
    );

    let path = std::env::temp_dir().join(format!(
        "voxid-adr0113-shm-fallback-{}.bin",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);

    let mut backend = MacOsShmAudioBackend::open_file(&path).expect("open file-backed shm");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o666, "file-backed shm must have 0o666 permissions");

    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(0),
            name: "Fallback Mic".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .unwrap();

    let reader = ShmArena::open_existing_file(&path).expect("open_existing_file must succeed");
    assert_eq!(reader.header().magic, SHM_ARENA_MAGIC);
    assert_eq!(reader.header().protocol_version, SHM_PROTOCOL_VERSION);
    let slot = reader.device_name_slot(0).expect("slot 0");
    let (_gen, present, enabled, name) = slot.read_device_meta().expect("slot 0 meta");
    assert!(present);
    assert!(enabled);
    assert_eq!(name, "Fallback Mic");

    drop(reader);
    drop(backend);
    let _ = std::fs::remove_file(&path);
}
