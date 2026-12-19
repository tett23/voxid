#![cfg(target_os = "macos")]

use std::sync::Arc;

use voxid::backend::ring::OwnedSharedRing;
use voxid::io_macos::PrimedOutputRingReader;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn adr0188_i3_a3_primed_output_ring_reader_zero_alloc() {
    let ring = Arc::new(OwnedSharedRing::new(4096));
    ring.reset(true);
    let mut reader = PrimedOutputRingReader::new(Arc::clone(&ring));
    let mut dst = vec![0.0_f32; 128 * 2];
    let block = vec![0.8_f32; 128 * 2];
    let small_block = vec![0.8_f32; 64 * 2];

    // Pre-fill enough data for priming.
    for _ in 0..4 {
        assert_eq!(ring.as_view().write_frames(&block), 128);
    }

    reset_thread_counters();
    set_thread_counting(true);

    // Priming wait (if any) + fade-in ramp.
    reader.read_interleaved(&mut dst);
    reader.read_interleaved(&mut dst);
    reader.read_interleaved(&mut dst);
    reader.read_interleaved(&mut dst);

    // Underrun fade-out across partial and full empty blocks.
    reader.read_interleaved(&mut dst);
    reader.read_interleaved(&mut dst);

    set_thread_counting(false);
    // Refill for recovery outside allocation measurement? Actually write_frames is lock-free & zero-alloc too.
    assert_eq!(ring.as_view().write_frames(&small_block), 64);
    set_thread_counting(true);

    // Recovery fade-in.
    reader.read_interleaved(&mut dst);

    set_thread_counting(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "PrimedOutputRingReader::read_interleaved must not allocate"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "PrimedOutputRingReader::read_interleaved must not deallocate"
    );
}
