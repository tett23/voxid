//! Isolated global allocator live/peak bytes test for ADR 0017
//! (docs/adr/0017-embedded-profiler-and-telemetry.md).

use voxid::profiler::alloc::{CountingAllocator, reset_peak, snapshot};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn adr0017_i5_counting_allocator_tracks_live_and_peak_bytes() {
    reset_peak();
    let before = snapshot();

    let buf = vec![0_u8; 1024];
    let during = snapshot();
    assert!(
        during.live_bytes >= before.live_bytes + 1024,
        "live_bytes must increase by at least 1024 bytes"
    );
    assert!(
        during.peak_bytes >= during.live_bytes,
        "peak_bytes must be >= live_bytes"
    );
    let peak_during = during.peak_bytes;

    drop(buf);
    let after = snapshot();
    assert_eq!(
        after.live_bytes, before.live_bytes,
        "live_bytes must return to baseline after deallocation"
    );
    assert!(
        after.peak_bytes >= peak_during,
        "peak_bytes must retain the high-water mark after deallocation"
    );
}
