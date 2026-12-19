//! Integration tests for root ADR 0184: Linux RTKit staged priority control
//! (docs/adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md).

#![cfg(target_os = "linux")]

use voxid::profiler::ProfilerAggregator;
use voxid::rt_workgroup::{
    AudioWorkgroup, LinuxAudioWorkgroup, MockRtKitClient, RtKitLimits, RtScheduleConfig,
    RtScheduleError, RtScheduleMode, RtWorkgroupGuard, RttimeLimit,
};

fn default_config() -> RtScheduleConfig {
    RtScheduleConfig {
        sample_rate_hz: 48_000,
        block_frames: 64,
        rt_priority: 70,
    }
}

#[test]
fn adr0184_i5_a4_linux_live_join_leave_and_safe_fallback() {
    let cfg = default_config();
    let mut guard = RtWorkgroupGuard::enter(LinuxAudioWorkgroup::new(), &cfg);
    let outcome = guard.outcome();

    match outcome.mode {
        RtScheduleMode::RtPriority => {
            assert_eq!(outcome.fallback_reason, None);
        }
        RtScheduleMode::Standard => {
            assert!(
                matches!(
                    outcome.fallback_reason,
                    Some(RtScheduleError::PermissionDenied | RtScheduleError::DeviceUnavailable)
                ),
                "unexpected Linux RT fallback reason: {:?}",
                outcome.fallback_reason
            );
        }
        other => panic!("unexpected Linux RT schedule mode: {other:?}"),
    }

    assert!(guard.leave().is_ok());
    assert!(guard.leave().is_ok());
    drop(guard);
}

#[test]
fn adr0184_i4_a2_a4_linux_rtkit_stage1_clamps_priority_and_rttime() {
    // Case A: soft_usec = None (RLIM_INFINITY) adjusted down to rttime_usec_max,
    // hard_usec untouched, priority 95 clamped to max_realtime_priority 20.
    let cfg_high = RtScheduleConfig {
        sample_rate_hz: 48_000,
        block_frames: 64,
        rt_priority: 95,
    };
    let limits = RtKitLimits {
        max_realtime_priority: 20,
        min_nice_level: -15,
        rttime_usec_max: 200_000,
    };
    let client = MockRtKitClient::new(
        limits,
        RttimeLimit {
            soft_usec: None,
            hard_usec: Some(500_000),
        },
    );
    let state = client.state_handle();
    {
        let mut wg = LinuxAudioWorkgroup::with_rtkit(Box::new(client));
        assert_eq!(wg.join(&cfg_high), Ok(RtScheduleMode::RtPriority));
        assert!(wg.is_joined());
        assert_eq!(wg.fallback_reason(), None);
        assert_eq!(state.set_rlimit_calls(), vec![200_000]);
        assert_eq!(
            state.current_rttime(),
            RttimeLimit {
                soft_usec: Some(200_000),
                hard_usec: Some(500_000),
            }
        );
        let rt_calls = state.realtime_calls();
        assert_eq!(rt_calls.len(), 1);
        assert_ne!(rt_calls[0].0, 0);
        assert_eq!(rt_calls[0].1, 20);
        assert!(wg.leave().is_ok());
        assert!(!wg.is_joined());
    }

    // Case B: soft_usec exceeds max and hard_usec < rttime_usec_max -> min(max, hard).
    let client_hard_bound = MockRtKitClient::new(
        limits,
        RttimeLimit {
            soft_usec: Some(400_000),
            hard_usec: Some(150_000),
        },
    );
    let state_hard_bound = client_hard_bound.state_handle();
    {
        let mut guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(client_hard_bound)),
            &cfg_high,
        );
        assert_eq!(guard.outcome().mode, RtScheduleMode::RtPriority);
        assert_eq!(state_hard_bound.set_rlimit_calls(), vec![150_000]);
        assert_eq!(state_hard_bound.current_rttime().hard_usec, Some(150_000));
        assert!(guard.leave().is_ok());
    }

    // Case C: soft_usec already <= rttime_usec_max -> set_rlimit_rttime_soft not called.
    let client_ok_rlimit = MockRtKitClient::new(
        limits,
        RttimeLimit {
            soft_usec: Some(100_000),
            hard_usec: Some(500_000),
        },
    );
    let state_ok_rlimit = client_ok_rlimit.state_handle();
    {
        let mut guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(client_ok_rlimit)),
            &cfg_high,
        );
        assert_eq!(guard.outcome().mode, RtScheduleMode::RtPriority);
        assert!(state_ok_rlimit.set_rlimit_calls().is_empty());
        assert!(guard.leave().is_ok());
    }

    // Case D: set_rlimit_rttime_soft failure skips make_thread_realtime.
    let client_rlimit_fail = MockRtKitClient::new(
        limits,
        RttimeLimit {
            soft_usec: None,
            hard_usec: None,
        },
    )
    .with_set_rlimit_error(RtScheduleError::PermissionDenied);
    let state_rlimit_fail = client_rlimit_fail.state_handle();
    {
        let mut guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(client_rlimit_fail)),
            &cfg_high,
        );
        assert!(state_rlimit_fail.realtime_calls().is_empty());
        assert_eq!(state_rlimit_fail.set_rlimit_calls(), vec![200_000]);
        assert!(guard.leave().is_ok());
    }

    // Case E: max_realtime_priority == 0 does not panic and skips make_thread_realtime.
    let zero_prio_client = MockRtKitClient::new(
        RtKitLimits {
            max_realtime_priority: 0,
            min_nice_level: 0,
            rttime_usec_max: 200_000,
        },
        RttimeLimit {
            soft_usec: Some(100_000),
            hard_usec: Some(200_000),
        },
    );
    let zero_prio_state = zero_prio_client.state_handle();
    {
        let mut guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(zero_prio_client)),
            &cfg_high,
        );
        assert!(zero_prio_state.realtime_calls().is_empty());
        assert!(zero_prio_state.high_priority_calls().is_empty());
        assert!(guard.leave().is_ok());
    }

    // Case F: rttime_usec_max == 0 does not panic and skips make_thread_realtime.
    let zero_rttime_client = MockRtKitClient::new(
        RtKitLimits {
            max_realtime_priority: 20,
            min_nice_level: 0,
            rttime_usec_max: 0,
        },
        RttimeLimit {
            soft_usec: None,
            hard_usec: None,
        },
    );
    let zero_rttime_state = zero_rttime_client.state_handle();
    {
        let mut guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(zero_rttime_client)),
            &cfg_high,
        );
        assert!(zero_rttime_state.realtime_calls().is_empty());
        assert!(zero_rttime_state.set_rlimit_calls().is_empty());
        assert!(guard.leave().is_ok());
    }
}

#[test]
fn adr0184_i5_a2_a4_linux_rtkit_stage2_and_stage3_fallback_order() {
    let cfg = default_config();
    let limits = RtKitLimits {
        max_realtime_priority: 20,
        min_nice_level: -15,
        rttime_usec_max: 200_000,
    };
    let ok_rlimit = RttimeLimit {
        soft_usec: Some(100_000),
        hard_usec: Some(200_000),
    };

    // Case A: Stage 1 denied, Stage 2 denied (in unprivileged CI), Stage 3 succeeds.
    let stage3_client = MockRtKitClient::new(limits, ok_rlimit)
        .with_initial_nice(0)
        .with_realtime_error(RtScheduleError::PermissionDenied);
    let stage3_state = stage3_client.state_handle();
    {
        let mut guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(stage3_client)),
            &cfg,
        );
        assert_eq!(stage3_state.realtime_calls().len(), 1);
        if guard.outcome().mode == RtScheduleMode::Standard {
            assert_eq!(
                guard.outcome().fallback_reason,
                Some(RtScheduleError::PermissionDenied)
            );
            let hp_calls = stage3_state.high_priority_calls();
            assert_eq!(hp_calls.len(), 1);
            assert_ne!(hp_calls[0].0, 0);
            assert_eq!(hp_calls[0].1, -11);
            assert_eq!(stage3_state.current_nice(), -11);

            // Explicit leave() twice + Drop must restore original nice exactly once.
            assert!(guard.leave().is_ok());
            assert!(guard.leave().is_ok());
            assert_eq!(stage3_state.set_nice_calls(), vec![0]);
            assert_eq!(stage3_state.current_nice(), 0);
        }
    }
    assert!(stage3_state.set_nice_calls().len() <= 1);

    // Case B: min_nice_level == -5 clamps target from -11 to -5.
    let clamped_nice_client = MockRtKitClient::new(
        RtKitLimits {
            min_nice_level: -5,
            ..limits
        },
        ok_rlimit,
    )
    .with_initial_nice(2)
    .with_realtime_error(RtScheduleError::PermissionDenied);
    let clamped_nice_state = clamped_nice_client.state_handle();
    {
        let guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(clamped_nice_client)),
            &cfg,
        );
        if guard.outcome().mode == RtScheduleMode::Standard {
            assert_eq!(clamped_nice_state.high_priority_calls()[0].1, -5);
            assert_eq!(clamped_nice_state.current_nice(), -5);
        }
    }
    if !clamped_nice_state.high_priority_calls().is_empty() {
        assert_eq!(clamped_nice_state.set_nice_calls(), vec![2]);
        assert_eq!(clamped_nice_state.current_nice(), 2);
    }

    // Case C: min_nice_level >= 0 skips Stage 3 completely.
    let no_nice_client = MockRtKitClient::new(
        RtKitLimits {
            min_nice_level: 0,
            ..limits
        },
        ok_rlimit,
    )
    .with_realtime_error(RtScheduleError::PermissionDenied);
    let no_nice_state = no_nice_client.state_handle();
    {
        let guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(no_nice_client)),
            &cfg,
        );
        assert!(no_nice_state.high_priority_calls().is_empty());
        assert_eq!(no_nice_state.get_nice_calls(), 0);
        if guard.outcome().mode == RtScheduleMode::Standard {
            assert!(guard.outcome().fallback_reason.is_some());
        }
    }
    assert!(no_nice_state.set_nice_calls().is_empty());

    // Case D: get_thread_nice failure skips make_thread_high_priority.
    let get_nice_fail_client = MockRtKitClient::new(limits, ok_rlimit)
        .with_realtime_error(RtScheduleError::PermissionDenied)
        .with_get_nice_error(RtScheduleError::PermissionDenied);
    let get_nice_fail_state = get_nice_fail_client.state_handle();
    {
        let guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(get_nice_fail_client)),
            &cfg,
        );
        assert!(get_nice_fail_state.high_priority_calls().is_empty());
        if guard.outcome().mode == RtScheduleMode::Standard {
            assert!(guard.outcome().fallback_reason.is_some());
        }
    }
    assert!(get_nice_fail_state.set_nice_calls().is_empty());

    // Case E: All 3 stages fail -> no nice restore on leave() or Drop.
    let all_fail_client = MockRtKitClient::new(limits, ok_rlimit)
        .with_realtime_error(RtScheduleError::PermissionDenied)
        .with_high_priority_error(RtScheduleError::PermissionDenied);
    let all_fail_state = all_fail_client.state_handle();
    {
        let mut guard = RtWorkgroupGuard::enter(
            LinuxAudioWorkgroup::with_rtkit(Box::new(all_fail_client)),
            &cfg,
        );
        if guard.outcome().mode == RtScheduleMode::Standard {
            assert!(guard.outcome().fallback_reason.is_some());
            assert_eq!(all_fail_state.high_priority_calls().len(), 1);
            assert!(guard.leave().is_ok());
        }
    }
    assert!(all_fail_state.set_nice_calls().is_empty());
}

#[test]
fn adr0184_i6_a4_linux_rt_schedule_profiler_report_roundtrip() {
    let cfg = default_config();
    let guard = RtWorkgroupGuard::enter(LinuxAudioWorkgroup::new(), &cfg);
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
