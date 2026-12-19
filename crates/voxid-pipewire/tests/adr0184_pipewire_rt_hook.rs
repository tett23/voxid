//! Integration tests for root ADR 0184: PipeWire RT thread hook
//! (docs/adr/0184-windows-linux-rt-scheduling-and-ci-acceptance.md).

#![cfg(target_os = "linux")]

use voxid::rt_workgroup::{MockAudioWorkgroup, RtScheduleConfig, RtScheduleError, RtScheduleMode};
use voxid_pipewire::linux::PipeWireBackend;

#[test]
fn adr0184_a2_a4_pipewire_enter_rt_thread_safe_in_container() {
    let backend = PipeWireBackend::new();
    let cfg = RtScheduleConfig {
        sample_rate_hz: 48_000,
        block_frames: 64,
        rt_priority: 70,
    };

    let mut guard = backend.enter_rt_thread(&cfg);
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
                "unexpected PipeWire RT fallback reason: {:?}",
                outcome.fallback_reason
            );
        }
        other => panic!("unexpected PipeWire RT schedule mode: {other:?}"),
    }
    assert!(guard.leave().is_ok());
    assert!(guard.leave().is_ok());
    drop(guard);

    // Verify enter_rt_thread_with delegates cleanly to the injected workgroup.
    let mock = MockAudioWorkgroup::new(RtScheduleMode::RtPriority);
    let state = mock.state_handle();
    {
        let g = backend.enter_rt_thread_with(mock, &cfg);
        assert_eq!(g.outcome().mode, RtScheduleMode::RtPriority);
        assert_eq!(g.outcome().fallback_reason, None);
        assert_eq!(state.join_calls(), 1);
        assert!(state.is_joined());
    }
    assert_eq!(state.leave_calls(), 1);
    assert!(!state.is_joined());
}
