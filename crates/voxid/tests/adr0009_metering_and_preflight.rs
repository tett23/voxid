use std::path::PathBuf;

use voxid::config::VoxidConfig;
use voxid::driver::{
    Compatibility, DriverBundleInfo, DriverInstallState, DriverStatus, MicrophonePermission,
    Platform, PreflightWarning, SHM_PROTOCOL_VERSION, SystemAudioPermission, evaluate_preflight,
};
use voxid::engine::{Bs1770MeteringTap, MeteringTap};
use voxid::metering::{LevelFrame, LevelMeter, METER_SAMPLE_RATE_HZ};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::{
    AudioEngineStatus, ChannelId, ChannelMixerState, IoDirection, SnapshotId, VoxidShellState,
    WaveformBucket, WaveformRing,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn adr0009_i4_a3_bs1770_metering_tap_zero_alloc_and_matches_level_meter() {
    let mut tap = Bs1770MeteringTap::new(2);
    tap.reset(2);

    let mut direct_meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let (mut producer, mut consumer) = WaveformRing::new(64);

    let total_frames = 128 + 480 + 960;
    let mut frames: Vec<StereoFrame> = Vec::with_capacity(total_frames);
    for i in 0..total_frames {
        let phase = (i as f32) * 0.03;
        frames.push([phase.sin() * 0.5, phase.cos() * 0.4]);
    }

    let mut expected_subs = Vec::new();
    let mut expected_frames: Vec<LevelFrame> = Vec::new();
    direct_meter.process_frames_with_sub_buckets(
        &frames,
        |sub| expected_subs.push(sub),
        |lf| expected_frames.push(*lf),
    );
    assert_eq!(expected_frames.len(), 3); // (128 + 480 + 960) / 480 = 3
    assert_eq!(
        expected_subs.len(),
        total_frames / voxid::metering::SUB_BUCKET_FRAMES
    );

    let ch_id = ChannelId(1);
    reset_thread_counters();
    set_thread_counting(true);

    tap.process_channel(
        0,
        ch_id,
        &frames[..128],
        METER_SAMPLE_RATE_HZ,
        &mut producer,
    );
    tap.process_channel(
        0,
        ch_id,
        &frames[128..128 + 480],
        METER_SAMPLE_RATE_HZ,
        &mut producer,
    );
    tap.process_channel(
        0,
        ch_id,
        &frames[128 + 480..],
        METER_SAMPLE_RATE_HZ,
        &mut producer,
    );

    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);

    let mut actual = Vec::new();
    consumer.drain_into(|b| actual.push(b));
    assert_eq!(actual.len(), expected_subs.len());
    for (got, exp) in actual.iter().zip(expected_subs.iter()) {
        assert_eq!(got.channel_id, ch_id);
        assert_eq!(got.seq, exp.seq);
        assert!((got.peak_l_linear - exp.peak_linear[0]).abs() < 1e-6);
        assert!((got.peak_r_linear - exp.peak_linear[1]).abs() < 1e-6);
        assert!((got.rms_l_linear - exp.rms_linear[0]).abs() < 1e-6);
        assert!((got.rms_r_linear - exp.rms_linear[1]).abs() < 1e-6);
        assert_eq!(got.clipped, exp.clipped);
    }
    // Every 5th sub-bucket (seq 4, 9, 14) carries the matching 10 ms BS.1770 LevelFrame readout.
    for (idx, exp_lf) in expected_frames.iter().enumerate() {
        let got = &actual[(idx + 1) * 5 - 1];
        assert!((got.true_peak_dbtp - exp_lf.true_peak_dbtp).abs() < 1e-5);
        assert!((got.lufs_momentary - exp_lf.lufs_momentary).abs() < 1e-5);
    }
}

#[test]
fn adr0009_i5_frozen_view_drains_ring_without_mutating_history() {
    let mut state = VoxidShellState::new(
        SnapshotId("default".to_string()),
        vec![SnapshotId("default".to_string())],
        AudioEngineStatus {
            running: true,
            sample_rate_hz: 48_000,
            block_size_frames: 128,
            estimated_latency_ms: 2.67,
            latency_metrics: Default::default(),
            clock_mode: Default::default(),
            howling_mode: Default::default(),
            howling_tripped: false,
            current_attenuation_db: 0.0,
            recording_active: false,
            recording_elapsed_ms: 0,
            recording_dropped_frames: 0,
            recording_output_path: None,
            recording_start_path: None,
            recording_error: None,
            config_revision: 0,
        },
    );
    let ch = ChannelId(1);
    state.add_channel(ChannelMixerState {
        id: ch,
        name: "Input 01".to_string(),
        direction: IoDirection::Input,
        group_id: None,
        enabled: true,
        has_graph_node: true,
        solo: false,
        gain_db: 0.0,
        pan: 0.0,
        delay_ms: 0.0,
        phase_inverted: false,
        conversion_bypass: false,
        channel_mode: Default::default(),
        bus_sends: Vec::new(),
    });

    let (mut producer, mut consumer) = WaveformRing::new(512);
    for seq in 0..10_u64 {
        assert!(producer.push(WaveformBucket {
            channel_id: ch,
            seq,
            peak_l_linear: 0.25,
            peak_r_linear: 0.25,
            rms_l_linear: 0.15,
            rms_r_linear: 0.15,
            true_peak_dbtp: -12.0,
            lufs_momentary: -18.0,
            clipped: false,
        }));
    }
    state.drain_waveform_ring(&mut consumer);

    let before_len = state.histories[&ch].buckets.len();
    let before_last_seq = state.histories[&ch].buckets.back().map(|b| b.seq);
    assert_eq!(before_len, 10);
    assert_eq!(before_last_seq, Some(9));

    state.set_frozen(true);
    for seq in 10..5010_u64 {
        assert!(producer.push(WaveformBucket {
            channel_id: ch,
            seq,
            peak_l_linear: 0.9,
            peak_r_linear: 0.9,
            rms_l_linear: 0.6,
            rms_r_linear: 0.6,
            true_peak_dbtp: -1.0,
            lufs_momentary: -6.0,
            clipped: false,
        }));
        if seq % 256 == 0 {
            state.drain_waveform_ring(&mut consumer);
        }
    }
    state.drain_waveform_ring(&mut consumer);

    assert!(consumer.pop().is_none(), "consumer ring must be drained");
    assert_eq!(state.histories[&ch].buckets.len(), before_len);
    assert_eq!(
        state.histories[&ch].buckets.back().map(|b| b.seq),
        before_last_seq
    );
}

#[test]
fn adr0009_i6_a4_preflight_warns_without_blocking_virtual_routing() {
    let config = VoxidConfig::default();
    let status = DriverStatus {
        platform: Platform::MacOs,
        install: DriverInstallState::Installed(DriverBundleInfo {
            path: PathBuf::from("/Library/Audio/Plug-Ins/HAL/Voxid.driver"),
            bundle_id: "com.github.tett23.voxid.driver".to_string(),
            version: "0.1.0".to_string(),
            protocol_version: SHM_PROTOCOL_VERSION + 1,
        }),
        engine_version: "0.1.0".to_string(),
        engine_protocol_version: SHM_PROTOCOL_VERSION,
        compatibility: Compatibility::ProtocolMismatch {
            driver: SHM_PROTOCOL_VERSION + 1,
            engine: SHM_PROTOCOL_VERSION,
        },
        microphone: MicrophonePermission::Denied,
        system_audio: SystemAudioPermission::NotApplicable,
        pipewire: None,
    };

    let report = evaluate_preflight(&status, &config);
    assert!(report.virtual_routing_ready);
    assert!(
        report
            .warnings
            .contains(&PreflightWarning::DriverProtocolMismatch {
                driver: SHM_PROTOCOL_VERSION + 1,
                engine: SHM_PROTOCOL_VERSION,
            })
    );
    assert!(
        report
            .warnings
            .contains(&PreflightWarning::MicrophonePermissionNotAuthorized(
                MicrophonePermission::Denied
            ))
    );
}
