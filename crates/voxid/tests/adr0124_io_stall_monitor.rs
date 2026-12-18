//! Unit tests for ADR 0124: coreaudiod restart and I/O stall recovery (I1, I2, I3, A1).

use std::time::{Duration, Instant};

use voxid::io::{DEFAULT_IO_STALL_THRESHOLD, IoClockMode, IoStallMonitor};

#[test]
fn adr_0124_a1_i2_stall_monitor_does_not_trigger_below_500ms_on_callback_mode() {
    let t0 = Instant::now();
    let mut monitor = IoStallMonitor::new(0, 10, t0);
    assert_eq!(monitor.stall_threshold, Duration::from_millis(500));
    assert_eq!(DEFAULT_IO_STALL_THRESHOLD, Duration::from_millis(500));

    // 499 ms elapsed without callback progress -> must NOT trigger.
    let t499 = t0 + Duration::from_millis(499);
    assert!(!monitor.evaluate(IoClockMode::OutputCallbackDirect, 10, 0, t499, false));
    assert!(!monitor.evaluate(IoClockMode::FullDuplexCallback, 10, 0, t499, false));
}

#[test]
fn adr_0124_a1_i2_i5_stall_monitor_triggers_once_at_500ms_and_suppresses_while_in_progress() {
    let t0 = Instant::now();
    let mut monitor = IoStallMonitor::new(0, 10, t0);

    // 500 ms elapsed without callback progress -> triggers once.
    let t500 = t0 + Duration::from_millis(500);
    assert!(monitor.evaluate(IoClockMode::OutputCallbackDirect, 10, 0, t500, false));

    // Immediately re-evaluating (or while restart is in progress) must NOT duplicate trigger.
    assert!(!monitor.evaluate(IoClockMode::OutputCallbackDirect, 10, 0, t500, true));
    assert!(!monitor.evaluate(
        IoClockMode::OutputCallbackDirect,
        10,
        0,
        t500 + Duration::from_millis(100),
        false
    ));

    // FullDuplexCallback also triggers at 500 ms after last progress.
    let t1000 = t500 + Duration::from_millis(500);
    assert!(monitor.evaluate(IoClockMode::FullDuplexCallback, 10, 0, t1000, false));
}

#[test]
fn adr_0124_a1_i2_callback_progress_resets_stall_timer() {
    let t0 = Instant::now();
    let mut monitor = IoStallMonitor::new(0, 10, t0);

    // Progress at 400 ms resets the 500 ms window.
    let t400 = t0 + Duration::from_millis(400);
    assert!(!monitor.evaluate(IoClockMode::OutputCallbackDirect, 11, 0, t400, false));

    // At 899 ms (499 ms since last progress) -> still false.
    let t899 = t400 + Duration::from_millis(499);
    assert!(!monitor.evaluate(IoClockMode::OutputCallbackDirect, 11, 0, t899, false));

    // At 900 ms (500 ms since last progress) -> triggers.
    let t900 = t400 + Duration::from_millis(500);
    assert!(monitor.evaluate(IoClockMode::OutputCallbackDirect, 11, 0, t900, false));
}

#[test]
fn adr_0124_a1_i3_timer_fallback_ignores_callback_stall_when_generation_unchanged() {
    let t0 = Instant::now();
    let mut monitor = IoStallMonitor::new(3, 0, t0);

    let t_later = t0 + Duration::from_secs(10);
    assert!(!monitor.evaluate(IoClockMode::TimerFallback, 0, 3, t_later, false));
}

#[test]
fn adr_0124_a1_i1_i2_i3_generation_increase_triggers_once_even_in_timer_fallback() {
    let t0 = Instant::now();
    let mut monitor = IoStallMonitor::new(3, 0, t0);

    // Generation increased from 3 -> 4 triggers once even in TimerFallback.
    let t10 = t0 + Duration::from_millis(10);
    assert!(monitor.evaluate(IoClockMode::TimerFallback, 0, 4, t10, false));
    assert!(!monitor.evaluate(IoClockMode::TimerFallback, 0, 4, t10, false));

    // If a restart is already in progress, it must not trigger.
    assert!(!monitor.evaluate(IoClockMode::OutputCallbackDirect, 0, 5, t10, true));
}
