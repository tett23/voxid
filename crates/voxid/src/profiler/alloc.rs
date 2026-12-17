//! Global and thread-local allocation tracking for real-time verification
//! and telemetry (docs/adr/0017-embedded-profiler-and-telemetry.md).

use core::alloc::{GlobalAlloc, Layout};
use core::cell::Cell;
use core::sync::atomic::{AtomicU64, Ordering};
use std::alloc::System;

use super::clock::read_process_rss_bytes;
use super::{MemorySnapshot, ThreadKind};

static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static DEALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static REALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static DEALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE_BYTES: AtomicU64 = AtomicU64::new(0);
static PEAK_BYTES: AtomicU64 = AtomicU64::new(0);
static AUDIO_THREAD_ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static AUDIO_THREAD_DEALLOC_COUNT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static THREAD_KIND: Cell<ThreadKind> = const { Cell::new(ThreadKind::Other) };
    static THREAD_COUNTING: Cell<bool> = const { Cell::new(false) };
    static THREAD_ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static THREAD_DEALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static THREAD_ALLOC_BYTES: Cell<u64> = const { Cell::new(0) };
}

/// Global allocator wrapper that tracks process-wide and per-thread allocations
/// without performing heap allocations or blocking locks.
pub struct CountingAllocator;

fn update_peak(candidate: u64) {
    PEAK_BYTES.fetch_max(candidate, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let size = layout.size() as u64;
        ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(size, Ordering::Relaxed);
        let prev = LIVE_BYTES.fetch_add(size, Ordering::Relaxed);
        update_peak(prev.saturating_add(size));

        let _ = THREAD_KIND.try_with(|kind| {
            if kind.get() == ThreadKind::AudioRealtime {
                AUDIO_THREAD_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        });
        let _ = THREAD_COUNTING.try_with(|c| {
            if c.get() {
                let _ = THREAD_ALLOC_COUNT.try_with(|n| n.set(n.get().saturating_add(1)));
                let _ = THREAD_ALLOC_BYTES.try_with(|b| b.set(b.get().saturating_add(size)));
            }
        });

        // Safety: delegated directly to the system allocator with identical layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        let size = layout.size() as u64;
        DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        DEALLOC_BYTES.fetch_add(size, Ordering::Relaxed);
        LIVE_BYTES.fetch_sub(size, Ordering::Relaxed);

        let _ = THREAD_KIND.try_with(|kind| {
            if kind.get() == ThreadKind::AudioRealtime {
                AUDIO_THREAD_DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        });
        let _ = THREAD_COUNTING.try_with(|c| {
            if c.get() {
                let _ = THREAD_DEALLOC_COUNT.try_with(|n| n.set(n.get().saturating_add(1)));
            }
        });

        // Safety: `ptr` and `layout` match the original allocation from `System`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let old_size = layout.size() as u64;
        let new_size_u64 = new_size as u64;
        REALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        if new_size_u64 >= old_size {
            let delta = new_size_u64 - old_size;
            ALLOC_BYTES.fetch_add(delta, Ordering::Relaxed);
            let prev = LIVE_BYTES.fetch_add(delta, Ordering::Relaxed);
            update_peak(prev.saturating_add(delta));
        } else {
            let delta = old_size - new_size_u64;
            DEALLOC_BYTES.fetch_add(delta, Ordering::Relaxed);
            LIVE_BYTES.fetch_sub(delta, Ordering::Relaxed);
        }

        let _ = THREAD_KIND.try_with(|kind| {
            if kind.get() == ThreadKind::AudioRealtime {
                AUDIO_THREAD_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            }
        });
        let _ = THREAD_COUNTING.try_with(|c| {
            if c.get() {
                let _ = THREAD_ALLOC_COUNT.try_with(|n| n.set(n.get().saturating_add(1)));
                if new_size_u64 > old_size {
                    let _ = THREAD_ALLOC_BYTES
                        .try_with(|b| b.set(b.get().saturating_add(new_size_u64 - old_size)));
                }
            }
        });

        // Safety: delegated directly to the system allocator.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

/// Sets the current thread's [`ThreadKind`] for profiling and audio-thread checks.
pub fn set_thread_kind(kind: ThreadKind) {
    THREAD_KIND.with(|k| k.set(kind));
}

/// Returns the current thread's [`ThreadKind`].
#[must_use]
pub fn current_thread_kind() -> ThreadKind {
    THREAD_KIND.with(Cell::get)
}

/// Enables or disables per-thread allocation counting on the calling thread.
pub fn set_thread_counting(enabled: bool) {
    THREAD_COUNTING.with(|c| c.set(enabled));
}

/// Resets per-thread allocation and deallocation counters on the calling thread.
pub fn reset_thread_counters() {
    THREAD_ALLOC_COUNT.with(|n| n.set(0));
    THREAD_DEALLOC_COUNT.with(|n| n.set(0));
    THREAD_ALLOC_BYTES.with(|b| b.set(0));
}

/// Returns the number of allocations observed on the calling thread while counting was enabled.
#[must_use]
pub fn thread_alloc_count() -> usize {
    THREAD_ALLOC_COUNT.with(Cell::get)
}

/// Returns the number of deallocations observed on the calling thread while counting was enabled.
#[must_use]
pub fn thread_dealloc_count() -> usize {
    THREAD_DEALLOC_COUNT.with(Cell::get)
}

/// Returns the allocated bytes observed on the calling thread while counting was enabled.
#[must_use]
pub fn thread_alloc_bytes() -> u64 {
    THREAD_ALLOC_BYTES.with(Cell::get)
}

/// Resets the global `peak_bytes` high-water mark to the current `live_bytes`.
pub fn reset_peak() {
    let live = LIVE_BYTES.load(Ordering::Relaxed);
    PEAK_BYTES.store(live, Ordering::Relaxed);
}

/// Resets global audio-thread allocation/deallocation counters.
pub fn reset_audio_thread_counters() {
    AUDIO_THREAD_ALLOC_COUNT.store(0, Ordering::Relaxed);
    AUDIO_THREAD_DEALLOC_COUNT.store(0, Ordering::Relaxed);
}

/// Captures a snapshot of global allocator metrics and process RSS.
#[must_use]
pub fn snapshot() -> MemorySnapshot {
    let live = LIVE_BYTES.load(Ordering::Relaxed);
    let peak = PEAK_BYTES.load(Ordering::Relaxed).max(live);
    MemorySnapshot {
        alloc_count: ALLOC_COUNT.load(Ordering::Relaxed),
        dealloc_count: DEALLOC_COUNT.load(Ordering::Relaxed),
        realloc_count: REALLOC_COUNT.load(Ordering::Relaxed),
        alloc_bytes: ALLOC_BYTES.load(Ordering::Relaxed),
        dealloc_bytes: DEALLOC_BYTES.load(Ordering::Relaxed),
        live_bytes: live,
        peak_bytes: peak,
        audio_thread_alloc_count: AUDIO_THREAD_ALLOC_COUNT.load(Ordering::Relaxed),
        audio_thread_dealloc_count: AUDIO_THREAD_DEALLOC_COUNT.load(Ordering::Relaxed),
        rss_bytes: read_process_rss_bytes(),
    }
}
