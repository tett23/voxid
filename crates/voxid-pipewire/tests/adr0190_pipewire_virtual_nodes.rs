#![cfg(target_os = "linux")]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use voxid::backend::{
    AudioBackend, AudioBackendError, AudioFormat, DeviceDirection, DeviceId, DeviceLifecycleState,
    RealtimeAudioSlice, SHM_DEVICE_NAME_MAX_BYTES, VirtualDeviceSpec,
};
use voxid_pipewire::linux::{
    MockPipeWireDriver, PipeWireBackend, ensure_pipewire_rt_thread_for_policy, media_class,
};

fn make_spec(id: u32, name: &str, direction: DeviceDirection, enabled: bool) -> VirtualDeviceSpec {
    VirtualDeviceSpec {
        id: DeviceId(id),
        name: name.to_string(),
        direction,
        format: AudioFormat::stereo_48khz(256),
        enabled,
    }
}

#[test]
fn adr0190_i1_media_class_maps_input_to_sink_and_output_to_source() {
    assert_eq!(media_class(DeviceDirection::Input), "Audio/Sink");
    assert_eq!(media_class(DeviceDirection::Output), "Audio/Source");
}

#[test]
fn adr0190_i2_mock_driver_syncs_add_rename_reregister_enable_remove() {
    let mut mock = MockPipeWireDriver::new(true, Some("1.0.5".to_string()));
    mock.set_dynamic_property_update_supported(false);
    let mut backend = PipeWireBackend::with_driver(Box::new(mock));
    assert!(backend.is_daemon_connected());
    assert_eq!(backend.server_version(), Some("1.0.5"));

    let in_spec = make_spec(1, "Virtual Mic", DeviceDirection::Input, true);
    let out_spec = make_spec(2, "Virtual Out", DeviceDirection::Output, true);
    backend.add_device(in_spec).expect("add input");
    backend.add_device(out_spec).expect("add output");

    let in_props = backend.node_properties(DeviceId(1)).unwrap();
    let out_props = backend.node_properties(DeviceId(2)).unwrap();
    assert_eq!(in_props.media_class, "Audio/Sink");
    assert_eq!(out_props.media_class, "Audio/Source");
    let orig_stable_id = in_props.stable_node_id;
    let orig_slot_idx = backend.slot_index(DeviceId(1)).unwrap();

    // Multibyte UTF-8 rename exceeding 128 bytes must truncate on UTF-8 boundary
    // and preserve stable_node_id + slot_index across re-registration.
    let long_name = "あ".repeat(60); // 180 bytes in UTF-8
    backend
        .rename_device(DeviceId(1), &long_name)
        .expect("rename input");
    let renamed_props = backend.node_properties(DeviceId(1)).unwrap();
    assert_eq!(renamed_props.stable_node_id, orig_stable_id);
    assert_eq!(backend.slot_index(DeviceId(1)), Some(orig_slot_idx));
    assert_eq!(renamed_props.reregister_count, 1);
    assert!(renamed_props.node_description.len() <= SHM_DEVICE_NAME_MAX_BYTES);
    assert_eq!(renamed_props.node_description, renamed_props.node_nick);

    // Disabled output produces silence without incrementing xrun_count.
    backend
        .set_device_enabled(DeviceId(2), false)
        .expect("disable output");
    assert_eq!(
        backend.device_state(DeviceId(2)).unwrap(),
        DeviceLifecycleState::Disabled
    );
    let arena = backend.virtual_ring_arena();
    let out_slot_idx = backend.slot_index(DeviceId(2)).unwrap();
    let out_slot = arena.slot(DeviceDirection::Output, out_slot_idx).unwrap();
    let xruns_before = out_slot
        .ring
        .as_view()
        .header()
        .xrun_count
        .load(Ordering::Acquire);
    let mut samples = vec![1.0_f32; 64 * 2];
    backend.process_audio_block(&mut RealtimeAudioSlice {
        id: DeviceId(2),
        direction: DeviceDirection::Output,
        enabled: false,
        samples: &mut samples,
    });
    assert!(samples.iter().all(|&s| s == 0.0_f32));
    assert_eq!(
        out_slot
            .ring
            .as_view()
            .header()
            .xrun_count
            .load(Ordering::Acquire),
        xruns_before
    );

    // 33rd input/output must return CapacityExceeded without disturbing existing slots.
    for id in 10..41 {
        backend
            .add_device(make_spec(
                id,
                &format!("in-{id}"),
                DeviceDirection::Input,
                true,
            ))
            .expect("fill input slot");
    }
    assert_eq!(
        backend.add_device(make_spec(99, "overflow", DeviceDirection::Input, true)),
        Err(AudioBackendError::CapacityExceeded(DeviceDirection::Input))
    );

    backend.remove_device(DeviceId(1)).expect("remove input");
    assert!(backend.node_properties(DeviceId(1)).is_none());
    assert_eq!(backend.slot_index(DeviceId(1)), None);
}

#[test]
fn adr0190_i4_drop_and_daemon_disconnect_cleanup_without_panic() {
    use std::sync::Mutex;
    use voxid_pipewire::linux::{NameUpdateOutcome, PipeWireSessionDriver};

    struct TrackingDriver {
        removed: Arc<Mutex<Vec<DeviceId>>>,
        shutdown: Arc<AtomicBool>,
    }

    impl PipeWireSessionDriver for TrackingDriver {
        fn is_connected(&self) -> bool {
            !self.shutdown.load(Ordering::Acquire)
        }
        fn server_version(&self) -> Option<&str> {
            Some("1.0.0")
        }
        fn create_node(
            &mut self,
            _spec: &VirtualDeviceSpec,
            _stable_node_id: u64,
            _slot_index: usize,
            _arena: &Arc<voxid::backend::VirtualRingArena>,
        ) -> Result<Option<u32>, AudioBackendError> {
            Ok(Some(42))
        }
        fn update_node_name(
            &mut self,
            _id: DeviceId,
            _new_name: &str,
        ) -> Result<NameUpdateOutcome, AudioBackendError> {
            Ok(NameUpdateOutcome::UpdatedDynamically)
        }
        fn set_node_enabled(
            &mut self,
            _id: DeviceId,
            _enabled: bool,
        ) -> Result<(), AudioBackendError> {
            Ok(())
        }
        fn remove_node(&mut self, id: DeviceId) -> Result<(), AudioBackendError> {
            self.removed.lock().unwrap().push(id);
            Ok(())
        }
        fn drain_warnings(&mut self) -> Vec<String> {
            Vec::new()
        }
        fn shutdown(&mut self) {
            self.shutdown.store(true, Ordering::Release);
        }
    }

    let removed = Arc::new(Mutex::new(Vec::new()));
    let shutdown = Arc::new(AtomicBool::new(false));
    {
        let mut backend = PipeWireBackend::with_driver(Box::new(TrackingDriver {
            removed: Arc::clone(&removed),
            shutdown: Arc::clone(&shutdown),
        }));
        backend
            .add_device(make_spec(1, "In", DeviceDirection::Input, true))
            .unwrap();
        backend
            .add_device(make_spec(2, "Out", DeviceDirection::Output, true))
            .unwrap();

        backend.simulate_daemon_disconnect("socket closed");
        assert!(!backend.is_daemon_connected());
        assert_eq!(
            backend.device_state(DeviceId(1)).unwrap(),
            DeviceLifecycleState::Faulted
        );
        assert_eq!(
            backend.device_state(DeviceId(2)).unwrap(),
            DeviceLifecycleState::Faulted
        );
        let mut out_samples = vec![0.5_f32; 32 * 2];
        backend.process_audio_block(&mut RealtimeAudioSlice {
            id: DeviceId(2),
            direction: DeviceDirection::Output,
            enabled: true,
            samples: &mut out_samples,
        });
        assert!(out_samples.iter().all(|&s| s == 0.0_f32));
        let warnings = backend.take_warnings();
        assert!(
            warnings.iter().any(|w| w.contains("disconnected")),
            "expected disconnect warning, got {warnings:?}"
        );
    }

    let mut dropped_ids = removed.lock().unwrap().clone();
    dropped_ids.sort_by_key(|d| d.0);
    assert_eq!(dropped_ids, vec![DeviceId(1), DeviceId(2)]);
    assert!(shutdown.load(Ordering::Acquire));
}

#[test]
fn adr0190_i6_ensure_pipewire_rt_thread_preserves_existing_rt_policy() {
    let mut entered_fifo = false;
    assert!(!ensure_pipewire_rt_thread_for_policy(
        libc::SCHED_FIFO,
        || {
            entered_fifo = true;
        }
    ));
    assert!(!entered_fifo);

    let mut entered_rr = false;
    assert!(!ensure_pipewire_rt_thread_for_policy(
        libc::SCHED_RR,
        || {
            entered_rr = true;
        }
    ));
    assert!(!entered_rr);

    let mut entered_other = false;
    assert!(ensure_pipewire_rt_thread_for_policy(
        libc::SCHED_OTHER,
        || {
            entered_other = true;
        }
    ));
    assert!(entered_other);
}

#[cfg(feature = "native-pipewire")]
mod live {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};

    fn pw_dump_contains(needle: &str) -> bool {
        Command::new("pw-dump")
            .output()
            .ok()
            .is_some_and(|out| String::from_utf8_lossy(&out.stdout).contains(needle))
    }

    fn wait_for_pw_dump(needle: &str, expected_present: bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if pw_dump_contains(needle) == expected_present {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        pw_dump_contains(needle) == expected_present
    }

    #[test]
    fn adr0190_i1_i2_i4_a1_a4_live_pipewire_creates_renames_and_removes_nodes() {
        let (mut backend, warning) = PipeWireBackend::open_default();
        assert!(
            backend.is_daemon_connected(),
            "expected live PipeWire daemon in CI, warning={warning:?}"
        );

        let in_id = DeviceId(901);
        let out_id = DeviceId(902);
        backend
            .add_device(make_spec(901, "VoxidTestIn", DeviceDirection::Input, true))
            .expect("create virtual input (Audio/Sink)");
        backend
            .add_device(make_spec(
                902,
                "VoxidTestOut",
                DeviceDirection::Output,
                true,
            ))
            .expect("create virtual output (Audio/Source)");

        assert!(
            wait_for_pw_dump("voxid.in.901", true),
            "expected voxid.in.901 in pw-dump"
        );
        assert!(
            wait_for_pw_dump("voxid.out.902", true),
            "expected voxid.out.902 in pw-dump"
        );

        let dump =
            String::from_utf8_lossy(&Command::new("pw-dump").output().unwrap().stdout).to_string();
        assert!(
            dump.contains("Audio/Sink"),
            "expected Audio/Sink node in pw-dump"
        );
        assert!(
            dump.contains("Audio/Source"),
            "expected Audio/Source node in pw-dump"
        );
        assert!(
            dump.contains("VoxidTestIn"),
            "expected VoxidTestIn description"
        );
        assert!(
            dump.contains("VoxidTestOut"),
            "expected VoxidTestOut description"
        );

        let _ = Command::new("pw-link").arg("-l").output();

        let orig_stable = backend.node_properties(in_id).unwrap().stable_node_id;
        backend
            .rename_device(in_id, "VoxidTestInRenamed")
            .expect("rename virtual input");
        assert_eq!(
            backend.node_properties(in_id).unwrap().stable_node_id,
            orig_stable
        );
        assert!(
            wait_for_pw_dump("VoxidTestInRenamed", true),
            "expected renamed node description in pw-dump"
        );

        backend.remove_device(in_id).expect("remove virtual input");
        assert!(
            wait_for_pw_dump("voxid.in.901", false),
            "removed virtual input node must disappear from pw-dump"
        );

        drop(backend);
        assert!(
            wait_for_pw_dump("voxid.out.902", false),
            "dropped PipeWireBackend must leave zero orphan nodes"
        );
        let _ = out_id;
    }

    #[test]
    fn adr0190_i6_a2_live_pipewire_rt_hook_preserves_scheduler_and_streams_audio() {
        let (mut backend, warning) = PipeWireBackend::open_default();
        assert!(
            backend.is_daemon_connected(),
            "expected live PipeWire daemon in CI, warning={warning:?}"
        );
        backend
            .add_device(make_spec(910, "VoxidRtOut", DeviceDirection::Output, true))
            .expect("add rt output");
        let arena = backend.virtual_ring_arena();
        let slot_idx = backend.slot_index(DeviceId(910)).unwrap();
        let slot = arena.slot(DeviceDirection::Output, slot_idx).unwrap();
        let tone = vec![0.1_f32; 256 * 2];
        assert_eq!(slot.ring.as_view().write_frames(&tone), 256);

        let rt_cfg = voxid::rt_workgroup::RtScheduleConfig {
            sample_rate_hz: 48_000,
            block_frames: 256,
            rt_priority: 70,
        };
        let guard = backend.enter_rt_thread(&rt_cfg);
        assert!(matches!(
            guard.outcome().mode,
            voxid::rt_workgroup::RtScheduleMode::RtPriority
                | voxid::rt_workgroup::RtScheduleMode::Standard
        ));
        drop(guard);
        drop(backend);
    }
}
