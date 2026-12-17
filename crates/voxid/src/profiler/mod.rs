//! Embedded lightweight profiler and telemetry infrastructure
//! (docs/adr/0017-embedded-profiler-and-telemetry.md).

pub mod alloc;
pub mod clock;
pub mod report;
pub mod span;

use serde::{Deserialize, Serialize};

use crate::rt_workgroup::RtScheduleOutcome;

pub use clock::{now_ns, read_process_rss_bytes};
pub use report::{ProfilerAggregator, drain_global_samples, reset_global_profiler};
pub use span::{
    DEFAULT_SAMPLE_RING_CAPACITY, MAX_CALL_DEPTH, MAX_SPANS, ProfileScopeGuard,
    ProfilerSampleConsumer, ProfilerSampleProducer, ProfilerSampleRing, SPAN_ID_COUNT,
    dropped_samples, enter_span, is_enabled, lookup_span, register_span, reset_dropped_samples,
    set_enabled,
};

/// Pre-registered instrumentation span identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SpanId(pub u16);

/// Static metadata describing a registered span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanMeta {
    pub id: SpanId,
    pub name: &'static str,
    pub category: &'static str,
}

/// Classification of the thread that emitted a [`SpanSample`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThreadKind {
    AudioRealtime,
    Control,
    Ui,
    Other,
}

/// Fixed-size sample pushed from real-time threads through [`ProfilerSampleRing`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpanSample {
    pub span_id: SpanId,
    pub thread_kind: ThreadKind,
    pub start_ns: u64,
    pub duration_ns: u64,
    pub self_ns: u64,
    pub alloc_count: u32,
    pub alloc_bytes: u64,
}

/// Aggregated span statistics and percentile latencies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanStats {
    pub span_id: SpanId,
    pub name: String,
    pub category: String,
    pub call_count: u64,
    pub total_ns: u64,
    pub self_ns: u64,
    pub min_ns: u64,
    pub max_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub alloc_count: u64,
    pub alloc_bytes: u64,
}

/// 32-bucket logarithmic histogram of audio-thread block processing times.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockTimeHistogram {
    pub buckets: [u64; 32],
    pub total_blocks: u64,
    pub budget_ns: u64,
    pub overrun_count: u64,
}

/// Snapshot of allocator counters and OS process RSS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub alloc_count: u64,
    pub dealloc_count: u64,
    pub realloc_count: u64,
    pub alloc_bytes: u64,
    pub dealloc_bytes: u64,
    pub live_bytes: u64,
    pub peak_bytes: u64,
    pub audio_thread_alloc_count: u64,
    pub audio_thread_dealloc_count: u64,
    pub rss_bytes: Option<u64>,
}

/// Unified profiler report used for text tables, JSON export, and snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfilerReport {
    pub enabled: bool,
    pub dropped_samples: u64,
    pub memory: MemorySnapshot,
    pub block_histogram: BlockTimeHistogram,
    #[serde(default)]
    pub gui_frame_count: u64,
    pub hotspots: Vec<SpanStats>,
    #[serde(default)]
    pub rt_schedule: Option<RtScheduleOutcome>,
}

/// Records an execution span for the enclosing lexical scope.
///
/// Expands to an empty no-op block when the `profiling` feature is disabled.
#[macro_export]
macro_rules! profile_scope {
    ($span_id:expr) => {
        #[cfg(feature = "profiling")]
        let _voxid_profile_guard = $crate::profiler::enter_span($span_id);
        #[cfg(not(feature = "profiling"))]
        {
            let _ = &$span_id;
        }
    };
}
