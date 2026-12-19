#![cfg(unix)]

use core::sync::atomic::Ordering;

use voxid::backend::{
    AudioBackend, AudioBackendError, AudioFormat, DeviceDirection, DeviceId, DeviceLifecycleState,
    MacOsShmAudioBackend, SHM_ARENA_INPUT_SLOTS, SHM_ARENA_NAME, SHM_ARENA_OUTPUT_SLOTS, ShmArena,
    VirtualDeviceSpec,
};

fn unique_shm_name(tag: &str) -> String {
    let name = format!("/voxid-t106-{tag}-{}", std::process::id());
    assert!(name.len() < 31, "shm name too long: {name}");
    name
}

#[test]
fn adr0106_i1_shm_backend_syncs_add_rename_remove_and_generations() {
    assert!(SHM_ARENA_NAME.len() < 31);
    let shm_name = unique_shm_name("i1");
    let _ = ShmArena::unlink(&shm_name);

    {
        let mut backend = MacOsShmAudioBackend::open_named(&shm_name).unwrap();
        assert!(backend.arena().header().peer_alive.load(Ordering::Acquire));

        let in_id = DeviceId(0);
        let out_id = DeviceId(1);
        backend
            .add_device(VirtualDeviceSpec {
                id: in_id,
                name: "Virtual Mic".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap();
        backend
            .add_device(VirtualDeviceSpec {
                id: out_id,
                name: "Stream Out".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap();

        let in_slot = backend.arena().device_name_slot(0).unwrap();
        let (gen_in_1, present, enabled, name) = in_slot.read_device_meta().unwrap();
        assert!(present);
        assert!(enabled);
        assert_eq!(gen_in_1 % 2, 0);
        assert_eq!(name, "Virtual Mic");
        assert!(
            backend
                .arena()
                .slot(0)
                .unwrap()
                .header
                .active
                .load(Ordering::Acquire)
        );

        let out_slot = backend
            .arena()
            .device_name_slot(SHM_ARENA_INPUT_SLOTS)
            .unwrap();
        let (gen_out_1, present, enabled, name) = out_slot.read_device_meta().unwrap();
        assert!(present);
        assert!(enabled);
        assert_eq!(gen_out_1 % 2, 0);
        assert_eq!(name, "Stream Out");

        // Rename
        backend.rename_device(in_id, "Main Mic").unwrap();
        let (gen_in_2, present, enabled, name) = backend
            .arena()
            .device_name_slot(0)
            .unwrap()
            .read_device_meta()
            .unwrap();
        assert!(gen_in_2 > gen_in_1);
        assert_eq!(gen_in_2 % 2, 0);
        assert!(present);
        assert!(enabled);
        assert_eq!(name, "Main Mic");

        // Disable
        backend.set_device_enabled(in_id, false).unwrap();
        assert_eq!(
            backend.device_state(in_id).unwrap(),
            DeviceLifecycleState::Disabled
        );
        let (gen_in_3, present, enabled, name) = backend
            .arena()
            .device_name_slot(0)
            .unwrap()
            .read_device_meta()
            .unwrap();
        assert!(gen_in_3 > gen_in_2);
        assert_eq!(gen_in_3 % 2, 0);
        assert!(present);
        assert!(!enabled);
        assert_eq!(name, "Main Mic");
        assert!(
            !backend
                .arena()
                .slot(0)
                .unwrap()
                .header
                .active
                .load(Ordering::Acquire)
        );

        // Remove
        backend.remove_device(in_id).unwrap();
        let (gen_in_4, present, enabled, name) = backend
            .arena()
            .device_name_slot(0)
            .unwrap()
            .read_device_meta()
            .unwrap();
        assert!(gen_in_4 > gen_in_3);
        assert_eq!(gen_in_4 % 2, 0);
        assert!(!present);
        assert!(!enabled);
        assert!(name.is_empty());

        // Fill remaining capacity (32 inputs, 31 remaining outputs)
        for i in 0..SHM_ARENA_INPUT_SLOTS {
            backend
                .add_device(VirtualDeviceSpec {
                    id: DeviceId(100 + i as u32),
                    name: format!("In {i}"),
                    direction: DeviceDirection::Input,
                    format: AudioFormat::stereo_48khz(128),
                    enabled: true,
                })
                .unwrap();
        }
        let err = backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(999),
                name: "Overflow In".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap_err();
        assert_eq!(
            err,
            AudioBackendError::CapacityExceeded(DeviceDirection::Input)
        );

        for i in 1..SHM_ARENA_OUTPUT_SLOTS {
            backend
                .add_device(VirtualDeviceSpec {
                    id: DeviceId(200 + i as u32),
                    name: format!("Out {i}"),
                    direction: DeviceDirection::Output,
                    format: AudioFormat::stereo_48khz(128),
                    enabled: true,
                })
                .unwrap();
        }
        let err = backend
            .add_device(VirtualDeviceSpec {
                id: DeviceId(998),
                name: "Overflow Out".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            })
            .unwrap_err();
        assert_eq!(
            err,
            AudioBackendError::CapacityExceeded(DeviceDirection::Output)
        );
    }

    // Drop must set peer_alive = false
    let observer = ShmArena::open_existing(&shm_name).unwrap();
    assert!(!observer.header().peer_alive.load(Ordering::Acquire));
    drop(observer);
    let _ = ShmArena::unlink(&shm_name);
}

#[test]
fn adr0106_i2_shm_create_sets_0666_permissions() {
    use std::ffi::CString;

    let shm_name = unique_shm_name("i2");
    let _ = ShmArena::unlink(&shm_name);

    let prev_umask = unsafe { libc::umask(0o022) };
    let arena = ShmArena::create_or_open(&shm_name).unwrap();
    unsafe {
        libc::umask(prev_umask);
    }

    let c_name = CString::new(shm_name.as_str()).unwrap();
    let fd = unsafe { libc::shm_open(c_name.as_ptr(), libc::O_RDONLY, 0) };
    assert!(fd >= 0);

    let mut stat: libc::stat = unsafe { core::mem::zeroed() };
    let rc = unsafe { libc::fstat(fd, &mut stat) };
    unsafe {
        libc::close(fd);
    }
    assert_eq!(rc, 0);
    #[cfg(target_os = "macos")]
    assert_eq!(stat.st_mode & 0o777, 0o666);
    #[cfg(not(target_os = "macos"))]
    assert_eq!(stat.st_mode & 0o777, 0o600);

    drop(arena);
    let _ = ShmArena::unlink(&shm_name);
}
