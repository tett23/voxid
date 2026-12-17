use voxid::backend::{
    AudioBackend, AudioBackendError, AudioFormat, DeviceDirection, DeviceId, DeviceLifecycleState,
    MemoryAudioBackend, RealtimeAudioSlice, SharedRing, VirtualDeviceSpec,
};

fn valid_spec(id: u32, direction: DeviceDirection, enabled: bool) -> VirtualDeviceSpec {
    VirtualDeviceSpec {
        id: DeviceId(id),
        name: format!("dev-{id}"),
        direction,
        format: AudioFormat::stereo_48khz(128),
        enabled,
    }
}

#[test]
fn adr0002_i1_rejects_non_48khz_or_non_stereo_format() {
    let mut backend = MemoryAudioBackend::new();

    let bad_rate = AudioFormat {
        sample_rate_hz: 44_100,
        channels: 2,
        frames_per_buffer: 128,
    };
    let err_rate = backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(1),
            name: "bad-rate".to_string(),
            direction: DeviceDirection::Input,
            format: bad_rate,
            enabled: true,
        })
        .unwrap_err();
    assert_eq!(err_rate, AudioBackendError::UnsupportedFormat(bad_rate));

    let bad_channels = AudioFormat {
        sample_rate_hz: 48_000,
        channels: 1,
        frames_per_buffer: 128,
    };
    let err_ch = backend
        .add_device(VirtualDeviceSpec {
            id: DeviceId(2),
            name: "bad-ch".to_string(),
            direction: DeviceDirection::Output,
            format: bad_channels,
            enabled: true,
        })
        .unwrap_err();
    assert_eq!(err_ch, AudioBackendError::UnsupportedFormat(bad_channels));

    assert!(backend.list_devices().is_empty());
}

#[test]
fn adr0002_i2_a1_supports_10_plus_inputs_and_outputs_within_capacity() {
    let mut backend = MemoryAudioBackend::new();
    let caps = backend.capabilities();
    assert_eq!(caps.max_inputs, 32);
    assert_eq!(caps.max_outputs, 32);

    // Add 10 inputs and 10 outputs first (minimum requirement).
    for i in 0..10 {
        backend
            .add_device(valid_spec(100 + i, DeviceDirection::Input, true))
            .unwrap();
        backend
            .add_device(valid_spec(200 + i, DeviceDirection::Output, true))
            .unwrap();
    }
    assert_eq!(backend.list_devices().len(), 20);

    // Fill remaining capacity up to 32 inputs and 32 outputs.
    for i in 10..32 {
        backend
            .add_device(valid_spec(100 + i, DeviceDirection::Input, true))
            .unwrap();
        backend
            .add_device(valid_spec(200 + i, DeviceDirection::Output, true))
            .unwrap();
    }
    assert_eq!(backend.list_devices().len(), 64);

    // 33rd input and 33rd output must fail with CapacityExceeded.
    assert_eq!(
        backend.add_device(valid_spec(999, DeviceDirection::Input, true)),
        Err(AudioBackendError::CapacityExceeded(DeviceDirection::Input))
    );
    assert_eq!(
        backend.add_device(valid_spec(1000, DeviceDirection::Output, true)),
        Err(AudioBackendError::CapacityExceeded(DeviceDirection::Output))
    );
}

#[test]
fn adr0002_i3_rejects_duplicate_device_id() {
    let mut backend = MemoryAudioBackend::new();
    backend
        .add_device(valid_spec(42, DeviceDirection::Input, true))
        .unwrap();

    let dup = VirtualDeviceSpec {
        id: DeviceId(42),
        name: "other-name".to_string(),
        direction: DeviceDirection::Output,
        format: AudioFormat::stereo_48khz(128),
        enabled: false,
    };
    assert_eq!(
        backend.add_device(dup),
        Err(AudioBackendError::DuplicateDeviceId(DeviceId(42)))
    );

    assert_eq!(
        backend.device_state(DeviceId(42)),
        Ok(DeviceLifecycleState::Enabled)
    );
    let list = backend.list_devices();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "dev-42");
}

#[test]
fn adr0002_i4_disabled_device_outputs_silence_and_keeps_registration() {
    let mut backend = MemoryAudioBackend::new();
    backend
        .add_device(valid_spec(7, DeviceDirection::Output, true))
        .unwrap();

    // Pre-fill ring with non-zero audio.
    let input_samples = [0.5_f32; 128 * 2];
    backend
        .write_ring_frames(DeviceId(7), &input_samples)
        .unwrap();

    // Disable device.
    backend.set_device_enabled(DeviceId(7), false).unwrap();
    assert_eq!(
        backend.device_state(DeviceId(7)),
        Ok(DeviceLifecycleState::Disabled)
    );
    assert_eq!(backend.list_devices().len(), 1);

    let mut out_buf = [0.9_f32; 128 * 2];
    let mut slice = RealtimeAudioSlice {
        id: DeviceId(7),
        direction: DeviceDirection::Output,
        enabled: false,
        samples: &mut out_buf,
    };
    backend.process_realtime_slice(&mut slice);
    assert!(slice.samples.iter().all(|&s| s == 0.0_f32));
}

#[test]
fn adr0002_i5_removed_device_frees_slot_for_reuse() {
    let mut backend = MemoryAudioBackend::new();
    for i in 0..32 {
        backend
            .add_device(valid_spec(i, DeviceDirection::Input, true))
            .unwrap();
    }
    assert_eq!(
        backend.add_device(valid_spec(99, DeviceDirection::Input, true)),
        Err(AudioBackendError::CapacityExceeded(DeviceDirection::Input))
    );

    backend.remove_device(DeviceId(15)).unwrap();
    assert_eq!(
        backend.device_state(DeviceId(15)),
        Err(AudioBackendError::DeviceNotFound(DeviceId(15)))
    );

    // Slot is freed and can be reused immediately.
    backend
        .add_device(valid_spec(99, DeviceDirection::Input, true))
        .unwrap();
    assert_eq!(backend.list_devices().len(), 32);
}

#[test]
fn adr0002_i7_ringbuf_handles_exact_capacity_and_overflow_safely() {
    const CAPACITY_FRAMES: usize = 4;
    let mut backing = vec![0_u8; SharedRing::required_bytes(CAPACITY_FRAMES)];
    let ring = SharedRing::init_in_bytes(&mut backing, CAPACITY_FRAMES).unwrap();

    // Write exactly N frames (4 frames = 8 f32 samples).
    let exact = [1.0_f32, -1.0, 2.0, -2.0, 3.0, -3.0, 4.0, -4.0];
    let written = ring.write_frames(&exact);
    assert_eq!(written, CAPACITY_FRAMES);
    assert_eq!(
        ring.header()
            .write_pos
            .load(std::sync::atomic::Ordering::Relaxed),
        4
    );
    assert_eq!(
        ring.header()
            .xrun_count
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );

    // Writing (N+1)-th frame must not panic or corrupt existing N frames, and increments xrun_count.
    let overflow = [9.0_f32, -9.0];
    let written_overflow = ring.write_frames(&overflow);
    assert_eq!(written_overflow, 0);
    assert_eq!(
        ring.header()
            .xrun_count
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );

    // Read N frames back intact.
    let mut out = [0.0_f32; 8];
    let read = ring.read_frames(&mut out);
    assert_eq!(read, CAPACITY_FRAMES);
    assert_eq!(out, exact);
    assert_eq!(
        ring.header()
            .read_pos
            .load(std::sync::atomic::Ordering::Relaxed),
        4
    );

    // Reading when empty must silence-fill and increment xrun_count.
    let mut underrun_out = [1.0_f32; 4];
    let read_empty = ring.read_frames(&mut underrun_out);
    assert_eq!(read_empty, 0);
    assert!(underrun_out.iter().all(|&s| s == 0.0_f32));
    assert_eq!(
        ring.header()
            .xrun_count
            .load(std::sync::atomic::Ordering::Relaxed),
        2
    );
}

#[test]
fn adr0002_a5_peer_disconnect_degrades_safely_to_faulted_silence() {
    let mut backend = MemoryAudioBackend::new();
    backend
        .add_device(valid_spec(10, DeviceDirection::Output, true))
        .unwrap();

    let input_samples = [0.25_f32; 128 * 2];
    backend
        .write_ring_frames(DeviceId(10), &input_samples)
        .unwrap();

    // Simulate peer disconnect.
    backend.set_peer_alive(DeviceId(10), false).unwrap();

    let mut out_buf = [0.75_f32; 128 * 2];
    let mut slice = RealtimeAudioSlice {
        id: DeviceId(10),
        direction: DeviceDirection::Output,
        enabled: true,
        samples: &mut out_buf,
    };
    backend.process_realtime_slice(&mut slice);

    assert!(slice.samples.iter().all(|&s| s == 0.0_f32));
    assert_eq!(
        backend.device_state(DeviceId(10)),
        Ok(DeviceLifecycleState::Faulted)
    );
}
