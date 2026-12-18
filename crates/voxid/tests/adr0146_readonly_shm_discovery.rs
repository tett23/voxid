//! Integration tests for ADR 0146 (non-destructive read-only SHM discovery).
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use voxid::backend::shm::{MacOsShmAudioBackend, SHM_ARENA_MAGIC, SHM_ARENA_TOTAL_SLOTS, ShmArena};
use voxid::backend::{AudioBackend, AudioFormat, DeviceDirection, DeviceId, VirtualDeviceSpec};
use voxid::driver::SHM_PROTOCOL_VERSION;

struct TempShmFile(PathBuf);

impl TempShmFile {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("voxid-adr0146-{tag}-{}.shm", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempShmFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn adr0146_i1_a1_inspect_file_does_not_modify_header_or_peer_alive() {
    let temp = TempShmFile::new("i1-a1");
    let mut backend = MacOsShmAudioBackend::open_file(temp.path()).expect("open_file");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "Voxid Mic".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add input");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(2),
            name: "Voxid Out".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add output");

    let header_before = {
        let h = backend.arena().header();
        (
            h.magic,
            h.protocol_version,
            h.max_input_slots,
            h.max_output_slots,
            h.engine_pid.load(Ordering::Acquire),
            h.peer_alive.load(Ordering::Acquire),
            h.reserved,
        )
    };
    let active_before: Vec<bool> = (0..SHM_ARENA_TOTAL_SLOTS)
        .map(|idx| {
            backend
                .arena()
                .slot(idx)
                .expect("slot")
                .header
                .active
                .load(Ordering::Acquire)
        })
        .collect();

    let snapshot = MacOsShmAudioBackend::inspect_file(temp.path()).expect("inspect_file");
    assert!(snapshot.header_valid);
    assert!(snapshot.peer_alive);
    assert_eq!(snapshot.protocol_version, SHM_PROTOCOL_VERSION);
    assert_eq!(snapshot.engine_pid, std::process::id());
    assert_eq!(snapshot.devices.len(), 2);

    drop(snapshot);

    let header_after = {
        let h = backend.arena().header();
        (
            h.magic,
            h.protocol_version,
            h.max_input_slots,
            h.max_output_slots,
            h.engine_pid.load(Ordering::Acquire),
            h.peer_alive.load(Ordering::Acquire),
            h.reserved,
        )
    };
    let active_after: Vec<bool> = (0..SHM_ARENA_TOTAL_SLOTS)
        .map(|idx| {
            backend
                .arena()
                .slot(idx)
                .expect("slot")
                .header
                .active
                .load(Ordering::Acquire)
        })
        .collect();

    assert_eq!(header_before, header_after);
    assert_eq!(active_before, active_after);
    assert!(
        header_after.5,
        "peer_alive must remain true after inspect_file"
    );
}

#[test]
fn adr0146_i2_a1_inspect_file_reads_present_input_and_output_slots() {
    let temp = TempShmFile::new("i2-a1");
    let mut backend = MacOsShmAudioBackend::open_file(temp.path()).expect("open_file");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(10),
            name: "Input Enabled".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add input 1");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(11),
            name: "Input Disabled".to_string(),
            direction: DeviceDirection::Input,
            format: AudioFormat::stereo_48khz(128),
            enabled: false,
        })
        .expect("add input 2");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(20),
            name: "Output Enabled".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: true,
        })
        .expect("add output 1");
    backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(21),
            name: "Output Disabled".to_string(),
            direction: DeviceDirection::Output,
            format: AudioFormat::stereo_48khz(128),
            enabled: false,
        })
        .expect("add output 2");

    let snapshot = MacOsShmAudioBackend::inspect_file(temp.path()).expect("inspect_file");
    assert!(snapshot.header_valid);
    assert!(snapshot.peer_alive);
    assert_eq!(
        snapshot.devices,
        vec![
            VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Input Enabled".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            },
            VirtualDeviceSpec {
                id: DeviceId(1),
                name: "Input Disabled".to_string(),
                direction: DeviceDirection::Input,
                format: AudioFormat::stereo_48khz(128),
                enabled: false,
            },
            VirtualDeviceSpec {
                id: DeviceId(0),
                name: "Output Enabled".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: true,
            },
            VirtualDeviceSpec {
                id: DeviceId(1),
                name: "Output Disabled".to_string(),
                direction: DeviceDirection::Output,
                format: AudioFormat::stereo_48khz(128),
                enabled: false,
            },
        ]
    );
}

#[test]
fn adr0146_i3_a1_inspect_file_returns_empty_when_peer_dead_or_invalid_header() {
    let temp = TempShmFile::new("i3-a1");
    let mut arena = ShmArena::create_or_open_file(temp.path()).expect("create_or_open_file");
    arena.initialize_arena(SHM_PROTOCOL_VERSION, 4242);
    arena
        .device_name_slot_mut(0)
        .expect("slot 0")
        .write_device_meta(true, true, "Ghost Mic");

    // 1. peer_alive == false
    arena
        .header_mut()
        .peer_alive
        .store(false, Ordering::Release);
    let dead_snapshot = MacOsShmAudioBackend::inspect_file(temp.path()).expect("inspect dead");
    assert!(dead_snapshot.header_valid);
    assert!(!dead_snapshot.peer_alive);
    assert!(dead_snapshot.devices.is_empty());

    // 2. magic mismatch (with peer_alive == true)
    arena.header_mut().peer_alive.store(true, Ordering::Release);
    arena.header_mut().magic = 0xDEAD_BEEF;
    let bad_magic = MacOsShmAudioBackend::inspect_file(temp.path()).expect("inspect bad magic");
    assert!(!bad_magic.header_valid);
    assert!(bad_magic.devices.is_empty());

    // 3. protocol_version mismatch
    arena.header_mut().magic = SHM_ARENA_MAGIC;
    arena.header_mut().protocol_version = SHM_PROTOCOL_VERSION + 99;
    let bad_proto = MacOsShmAudioBackend::inspect_file(temp.path()).expect("inspect bad proto");
    assert!(!bad_proto.header_valid);
    assert_eq!(bad_proto.protocol_version, SHM_PROTOCOL_VERSION + 99);
    assert!(bad_proto.devices.is_empty());
}
