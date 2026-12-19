//! Integration tests for root ADR 0184: Windows MMCSS real-time scheduling
//! (docs/adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md).

#![cfg(target_os = "windows")]

use voxid::profiler::ProfilerAggregator;
use voxid::rt_workgroup::{
    AudioWorkgroup, MockMmcssApi, RtScheduleConfig, RtScheduleError, RtScheduleMode,
    RtWorkgroupGuard, WindowsAudioWorkgroup,
};

fn default_config() -> RtScheduleConfig {
    RtScheduleConfig {
        sample_rate_hz: 48_000,
        block_frames: 64,
        rt_priority: 70,
    }
}

#[test]
fn adr0184_i1_i2_a3_windows_mmcss_live_enter_leave_lifecycle() {
    let cfg = default_config();
    let mut guard = RtWorkgroupGuard::enter(WindowsAudioWorkgroup::new(), &cfg);
    let outcome = guard.outcome();

    match outcome.mode {
        RtScheduleMode::RtPriority => {
            assert_eq!(outcome.fallback_reason, None);
        }
        RtScheduleMode::Standard => {
            assert!(
                matches!(
                    outcome.fallback_reason,
                    Some(
                        RtScheduleError::PermissionDenied
                            | RtScheduleError::OsError(1060 | 1062 | 1722)
                    )
                ),
                "unexpected MMCSS fallback reason: {:?}",
                outcome.fallback_reason
            );
        }
        other => panic!("unexpected Windows RT schedule mode: {other:?}"),
    }

    assert!(guard.leave().is_ok());
    assert!(guard.leave().is_ok());
    drop(guard);
}

#[test]
fn adr0184_i1_i2_i3_windows_mmcss_error_and_priority_fallback() {
    let cfg = default_config();

    // Case 1: ERROR_ACCESS_DENIED (5) -> PermissionDenied, no priority/revert calls.
    let denied_api = MockMmcssApi::new().with_set_characteristics_error(5);
    let denied_state = denied_api.state_handle();
    {
        let mut guard =
            RtWorkgroupGuard::enter(WindowsAudioWorkgroup::with_api(Box::new(denied_api)), &cfg);
        assert_eq!(guard.outcome().mode, RtScheduleMode::Standard);
        assert_eq!(
            guard.outcome().fallback_reason,
            Some(RtScheduleError::PermissionDenied)
        );
        assert!(denied_state.last_task_name_matches_pro_audio());
        assert_eq!(denied_state.set_characteristics_calls(), 1);
        assert_eq!(denied_state.set_priority_calls(), 0);
        assert!(guard.leave().is_ok());
    }
    assert_eq!(denied_state.revert_calls(), 0);

    // Case 2: Other Win32 error code -> OsError(code).
    let os_err_api = MockMmcssApi::new().with_set_characteristics_error(1722);
    let os_err_state = os_err_api.state_handle();
    {
        let guard =
            RtWorkgroupGuard::enter(WindowsAudioWorkgroup::with_api(Box::new(os_err_api)), &cfg);
        assert_eq!(guard.outcome().mode, RtScheduleMode::Standard);
        assert_eq!(
            guard.outcome().fallback_reason,
            Some(RtScheduleError::OsError(1722))
        );
    }
    assert_eq!(os_err_state.set_priority_calls(), 0);
    assert_eq!(os_err_state.revert_calls(), 0);

    // Case 3: AvSetMmThreadPriority failure keeps registration active and returns RtPriority.
    let prio_fail_api = MockMmcssApi::new().with_set_priority_error(5);
    let prio_fail_state = prio_fail_api.state_handle();
    {
        let mut wg = WindowsAudioWorkgroup::with_api(Box::new(prio_fail_api));
        assert_eq!(wg.join(&cfg), Ok(RtScheduleMode::RtPriority));
        assert!(wg.is_joined());
        assert!(!wg.is_priority_adjusted());
        assert_eq!(wg.task_index(), 42);
        assert_eq!(wg.fallback_reason(), None);
        assert_eq!(prio_fail_state.set_priority_calls(), 1);
        assert_eq!(prio_fail_state.last_priority(), 1);

        // Direct duplicate join returns AlreadyJoined without leaking the handle.
        assert_eq!(wg.join(&cfg), Err(RtScheduleError::AlreadyJoined));
        assert!(wg.is_joined());
        assert_eq!(prio_fail_state.set_characteristics_calls(), 1);
        assert_eq!(prio_fail_state.revert_calls(), 0);
    }
    assert_eq!(prio_fail_state.revert_calls(), 1);

    // Case 4: Explicit leave() twice followed by Drop calls revert exactly once.
    let ok_api = MockMmcssApi::new();
    let ok_state = ok_api.state_handle();
    {
        let mut guard =
            RtWorkgroupGuard::enter(WindowsAudioWorkgroup::with_api(Box::new(ok_api)), &cfg);
        assert_eq!(guard.outcome().mode, RtScheduleMode::RtPriority);
        assert_eq!(guard.outcome().fallback_reason, None);
        assert!(guard.leave().is_ok());
        assert!(guard.leave().is_ok());
        assert_eq!(ok_state.revert_calls(), 1);
    }
    assert_eq!(ok_state.revert_calls(), 1);

    // Case 5: Direct join() failure leaves fields clean and leave() does not call revert.
    let fail_direct_api = MockMmcssApi::new().with_set_characteristics_error(1062);
    let fail_direct_state = fail_direct_api.state_handle();
    {
        let mut wg = WindowsAudioWorkgroup::with_api(Box::new(fail_direct_api));
        assert_eq!(wg.join(&cfg), Err(RtScheduleError::OsError(1062)));
        assert!(!wg.is_joined());
        assert!(!wg.is_priority_adjusted());
        assert_eq!(wg.task_index(), 0);
        assert_eq!(wg.leave(), Ok(()));
    }
    assert_eq!(fail_direct_state.revert_calls(), 0);
}

#[test]
fn adr0184_i6_a3_windows_rt_schedule_profiler_report_roundtrip() {
    let cfg = default_config();
    let guard = RtWorkgroupGuard::enter(WindowsAudioWorkgroup::new(), &cfg);
    let outcome = guard.outcome();

    let mut agg = ProfilerAggregator::for_audio(48_000, 64);
    for _ in 0..98 {
        agg.record_block_duration(1_500);
    }
    for _ in 0..2 {
        agg.record_block_duration(1_500_000);
    }
    agg.set_rt_schedule(Some(outcome));

    let report = agg.report(10);
    assert_eq!(report.rt_schedule, Some(outcome));
    assert_eq!(report.block_histogram.p99_upper_ns(), 2_097_151);

    let text = report.to_text_table(10);
    let expected_mode_line = format!("RtSchedule: mode={}", outcome.mode.as_str());
    assert!(
        text.contains(&expected_mode_line),
        "text report missing {expected_mode_line}: {text}"
    );
    assert!(
        text.contains("2097151"),
        "text report missing p99_upper_ns: {text}"
    );

    let json = report.to_json_string();
    let expected_json_mode = format!("\"rt_schedule\":{{\"mode\":\"{}\"", outcome.mode.as_str());
    assert!(
        json.contains(&expected_json_mode),
        "json report missing {expected_json_mode}: {json}"
    );
    assert!(
        json.contains("\"p99_upper_ns\":2097151"),
        "json report missing p99_upper_ns: {json}"
    );
}
