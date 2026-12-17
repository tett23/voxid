//! Integration tests for ADR 0024: AudioWorkgroup and RT thread scheduling
//! (docs/adr/0024-audio-workgroup-and-rt-scheduling.md).

use voxid::profiler::{BlockTimeHistogram, ProfilerAggregator};
use voxid::rt_workgroup::{
    AudioWorkgroup, MockAudioWorkgroup, NoopAudioWorkgroup, RtScheduleConfig, RtScheduleError,
    RtScheduleMode, RtScheduleOutcome, RtWorkgroupGuard,
};

fn default_config() -> RtScheduleConfig {
    RtScheduleConfig {
        sample_rate_hz: 48_000,
        block_frames: 64,
        rt_priority: 70,
    }
}

#[test]
fn adr0024_i1_a1_workgroup_guard_enforces_symmetric_join_and_leave() {
    let cfg = default_config();

    // Case 1: enter -> Drop calls join once and leave once.
    let mock = MockAudioWorkgroup::new(RtScheduleMode::WorkgroupJoined);
    let state = mock.state_handle();
    {
        let guard = RtWorkgroupGuard::enter(mock, &cfg);
        assert_eq!(guard.outcome().mode, RtScheduleMode::WorkgroupJoined);
        assert_eq!(guard.outcome().fallback_reason, None);
        assert_eq!(state.join_calls(), 1);
        assert_eq!(state.leave_calls(), 0);
        assert!(state.is_joined());
    }
    assert_eq!(state.join_calls(), 1);
    assert_eq!(state.leave_calls(), 1);
    assert!(!state.is_joined());

    // Case 2: explicit leave() followed by Drop must not call leave() a second time.
    let mock2 = MockAudioWorkgroup::new(RtScheduleMode::RtPriority);
    let state2 = mock2.state_handle();
    {
        let mut guard = RtWorkgroupGuard::enter(mock2, &cfg);
        assert_eq!(guard.outcome().mode, RtScheduleMode::RtPriority);
        assert!(state2.is_joined());
        guard.leave().expect("first explicit leave succeeds");
        assert_eq!(state2.leave_calls(), 1);
        assert!(!state2.is_joined());
        // Calling leave again is a no-op / returns Ok(()) without calling workgroup.leave().
        guard.leave().expect("second explicit leave is idempotent");
        assert_eq!(state2.leave_calls(), 1);
    }
    assert_eq!(state2.join_calls(), 1);
    assert_eq!(state2.leave_calls(), 1);
    assert!(!state2.is_joined());
}

#[test]
fn adr0024_i2_a1_fallback_to_standard_on_permission_or_device_error() {
    let cfg = default_config();

    for err in [
        RtScheduleError::PermissionDenied,
        RtScheduleError::DeviceUnavailable,
        RtScheduleError::UnsupportedPlatform,
        RtScheduleError::OsError(1),
    ] {
        let mock = MockAudioWorkgroup::with_join_error(err);
        let state = mock.state_handle();
        {
            let guard = RtWorkgroupGuard::enter(mock, &cfg);
            assert_eq!(guard.outcome().mode, RtScheduleMode::Standard);
            assert_eq!(guard.outcome().fallback_reason, Some(err));
            assert!(!state.is_joined());
        }
        // Failed join must not trigger leave on Drop.
        assert_eq!(state.join_calls(), 1);
        assert_eq!(state.leave_calls(), 0);
    }
}

#[test]
fn adr0024_i4_a1_noop_workgroup_succeeds_for_wasm_and_headless() {
    let cfg = default_config();
    let noop = NoopAudioWorkgroup::new();
    assert!(!noop.is_joined());

    {
        let guard = RtWorkgroupGuard::enter(noop, &cfg);
        assert_eq!(guard.outcome().mode, RtScheduleMode::Standard);
        assert_eq!(guard.outcome().fallback_reason, None);
    }

    let mut noop2 = NoopAudioWorkgroup::new();
    assert_eq!(noop2.join(&cfg), Ok(RtScheduleMode::Standard));
    assert!(noop2.is_joined());
    assert_eq!(noop2.leave(), Ok(()));
    assert!(!noop2.is_joined());
}

#[test]
fn adr0024_i5_a3_histogram_p99_upper_ns_boundary_cases() {
    // Empty histogram -> 0
    let empty = BlockTimeHistogram::new(1_333_334);
    assert_eq!(empty.p99_upper_ns(), 0);

    // 1 block in bucket 10 (e.g. 1500 ns -> leading_zeros = 53 -> bucket 10 -> upper (1<<11)-1 = 2047)
    let mut single = BlockTimeHistogram::new(1_333_334);
    single.record(1500);
    assert_eq!(single.p99_upper_ns(), 2047);

    // 100 blocks: 99 in bucket 10, 1 in bucket 20 -> rank = ((100-1)*99)/100 + 1 = 99 -> bucket 10 (2047)
    let mut h99_1 = BlockTimeHistogram::new(1_333_334);
    for _ in 0..99 {
        h99_1.record(1500);
    }
    h99_1.record(1_500_000); // bucket 20 (1<<20..1<<21)
    assert_eq!(h99_1.p99_upper_ns(), 2047);

    // 100 blocks: 98 in bucket 10, 2 in bucket 20 -> rank 99 falls in bucket 20 -> (1<<21)-1 = 2_097_151
    let mut h98_2 = BlockTimeHistogram::new(1_333_334);
    for _ in 0..98 {
        h98_2.record(1500);
    }
    for _ in 0..2 {
        h98_2.record(1_500_000);
    }
    assert_eq!(h98_2.p99_upper_ns(), 2_097_151);

    // Max bucket (>= 31) -> 1 << 32
    let mut max_h = BlockTimeHistogram::new(1_333_334);
    max_h.record(u64::MAX);
    assert_eq!(max_h.p99_upper_ns(), 1_u64 << 32);

    // ProfilerReport text & JSON output includes p99_upper_ns and rt_schedule
    let mut agg = ProfilerAggregator::for_audio(48_000, 64);
    for _ in 0..98 {
        agg.record_block_duration(1500);
    }
    for _ in 0..2 {
        agg.record_block_duration(1_500_000);
    }
    agg.set_rt_schedule(Some(RtScheduleOutcome {
        mode: RtScheduleMode::WorkgroupJoined,
        fallback_reason: None,
    }));

    let report = agg.report(10);
    assert_eq!(report.block_histogram.p99_upper_ns(), 2_097_151);
    assert_eq!(
        report.rt_schedule,
        Some(RtScheduleOutcome {
            mode: RtScheduleMode::WorkgroupJoined,
            fallback_reason: None,
        })
    );

    let text = report.to_text_table(10);
    assert!(
        text.contains("2097151"),
        "text report must include p99_upper_ns: {text}"
    );
    assert!(
        text.contains("workgroup_joined"),
        "text report must include rt_schedule mode: {text}"
    );

    let json = report.to_json_string();
    assert!(
        json.contains("\"p99_upper_ns\":2097151"),
        "json report must include p99_upper_ns: {json}"
    );
    assert!(
        json.contains("\"mode\":\"workgroup_joined\""),
        "json report must include rt_schedule mode: {json}"
    );
}
