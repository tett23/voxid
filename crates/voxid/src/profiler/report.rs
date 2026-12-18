//! Block-time histogram, percentile aggregation, text table, JSON, and Chrome Trace export.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::alloc::snapshot as memory_snapshot;
use super::span::{
    SPAN_GUI_RENDER_FRAME, clear_global_samples, dropped_samples, is_enabled, lookup_span,
    pop_global_sample,
};
use super::{
    BlockTimeHistogram, ProfilerReport, ProfilerSampleConsumer, SpanId, SpanSample, SpanStats,
    ThreadKind,
};
use crate::rt_workgroup::{RtScheduleError, RtScheduleOutcome};

const PERCENTILE_WINDOW: usize = 1024;
const TRACE_SAMPLE_WINDOW: usize = 4096;

impl BlockTimeHistogram {
    /// Creates an empty 32-bucket logarithmic histogram with the given `budget_ns`.
    #[must_use]
    pub const fn new(budget_ns: u64) -> Self {
        Self {
            buckets: [0; 32],
            total_blocks: 0,
            budget_ns,
            overrun_count: 0,
        }
    }

    /// Creates a histogram whose `budget_ns` matches `(block_frames / sample_rate_hz) * 1e9`.
    #[must_use]
    pub fn for_audio(sample_rate_hz: u32, block_frames: usize) -> Self {
        let rate = u64::from(sample_rate_hz.max(1));
        let frames = (block_frames as u64).max(1);
        // Round up nanoseconds: e.g. 128 / 48_000 * 1e9 = 2_666_667 ns.
        let budget_ns = (frames * 1_000_000_000).div_ceil(rate);
        Self::new(budget_ns)
    }

    /// Records a single block processing duration in nanoseconds.
    pub fn record(&mut self, duration_ns: u64) {
        let bucket = if duration_ns == 0 {
            0
        } else {
            (63 - duration_ns.leading_zeros()).min(31) as usize
        };
        self.buckets[bucket] = self.buckets[bucket].saturating_add(1);
        self.total_blocks = self.total_blocks.saturating_add(1);
        if duration_ns > self.budget_ns {
            self.overrun_count = self.overrun_count.saturating_add(1);
        }
    }

    /// Resets all bucket counts, block totals, and overrun count while keeping `budget_ns`.
    pub fn reset(&mut self) {
        self.buckets = [0; 32];
        self.total_blocks = 0;
        self.overrun_count = 0;
    }

    /// Returns the upper bound in nanoseconds of the bucket containing the 99th percentile.
    /// Performs no heap allocations and returns `0` when `total_blocks == 0`.
    #[must_use]
    pub fn p99_upper_ns(&self) -> u64 {
        if self.total_blocks == 0 {
            return 0;
        }
        let target_rank = ((self.total_blocks - 1) * 99) / 100 + 1;
        let mut cumulative = 0_u64;
        for (bucket, &count) in self.buckets.iter().enumerate() {
            cumulative = cumulative.saturating_add(count);
            if cumulative >= target_rank {
                if bucket >= 31 {
                    return 1_u64 << 32;
                }
                return (1_u64 << (bucket + 1)) - 1;
            }
        }
        1_u64 << 32
    }
}

#[derive(Debug, Clone)]
struct SpanAccumulator {
    span_id: SpanId,
    call_count: u64,
    total_ns: u64,
    self_ns: u64,
    min_ns: u64,
    max_ns: u64,
    alloc_count: u64,
    alloc_bytes: u64,
    recent_durations: Vec<u64>,
    ring_pos: usize,
}

impl SpanAccumulator {
    fn new(span_id: SpanId) -> Self {
        Self {
            span_id,
            call_count: 0,
            total_ns: 0,
            self_ns: 0,
            min_ns: u64::MAX,
            max_ns: 0,
            alloc_count: 0,
            alloc_bytes: 0,
            recent_durations: Vec::new(),
            ring_pos: 0,
        }
    }

    fn record(&mut self, sample: &SpanSample) {
        self.call_count = self.call_count.saturating_add(1);
        self.total_ns = self.total_ns.saturating_add(sample.duration_ns);
        self.self_ns = self.self_ns.saturating_add(sample.self_ns);
        if sample.duration_ns < self.min_ns {
            self.min_ns = sample.duration_ns;
        }
        if sample.duration_ns > self.max_ns {
            self.max_ns = sample.duration_ns;
        }
        self.alloc_count = self
            .alloc_count
            .saturating_add(u64::from(sample.alloc_count));
        self.alloc_bytes = self.alloc_bytes.saturating_add(sample.alloc_bytes);

        if self.recent_durations.len() < PERCENTILE_WINDOW {
            self.recent_durations.push(sample.duration_ns);
        } else {
            self.recent_durations[self.ring_pos] = sample.duration_ns;
            self.ring_pos = (self.ring_pos + 1) % PERCENTILE_WINDOW;
        }
    }

    fn to_stats(&self) -> SpanStats {
        let meta = lookup_span(self.span_id);
        let name = meta
            .map(|m| m.name.to_string())
            .unwrap_or_else(|| format!("span_{}", self.span_id.0));
        let category = meta
            .map(|m| m.category.to_string())
            .unwrap_or_else(|| "unknown".to_string());

        let (p95_ns, p99_ns) = if self.recent_durations.is_empty() {
            (0, 0)
        } else {
            let mut sorted = self.recent_durations.clone();
            sorted.sort_unstable();
            let len = sorted.len();
            let p95_idx = ((len - 1) * 95) / 100;
            let p99_idx = ((len - 1) * 99) / 100;
            (sorted[p95_idx], sorted[p99_idx])
        };

        SpanStats {
            span_id: self.span_id,
            name,
            category,
            call_count: self.call_count,
            total_ns: self.total_ns,
            self_ns: self.self_ns,
            min_ns: if self.call_count == 0 { 0 } else { self.min_ns },
            max_ns: self.max_ns,
            p95_ns,
            p99_ns,
            alloc_count: self.alloc_count,
            alloc_bytes: self.alloc_bytes,
        }
    }
}

/// Control-thread aggregator collecting [`SpanSample`]s and block durations.
#[derive(Debug, Clone)]
pub struct ProfilerAggregator {
    spans: BTreeMap<u16, SpanAccumulator>,
    block_histogram: BlockTimeHistogram,
    trace_samples: Vec<SpanSample>,
    trace_pos: usize,
    rt_schedule: Option<RtScheduleOutcome>,
}

impl ProfilerAggregator {
    /// Creates a new aggregator with the given block-time `budget_ns`.
    #[must_use]
    pub fn new(budget_ns: u64) -> Self {
        Self {
            spans: BTreeMap::new(),
            block_histogram: BlockTimeHistogram::new(budget_ns),
            trace_samples: Vec::new(),
            trace_pos: 0,
            rt_schedule: None,
        }
    }

    /// Creates a new aggregator configured for `sample_rate_hz` and `block_frames`.
    #[must_use]
    pub fn for_audio(sample_rate_hz: u32, block_frames: usize) -> Self {
        Self {
            spans: BTreeMap::new(),
            block_histogram: BlockTimeHistogram::for_audio(sample_rate_hz, block_frames),
            trace_samples: Vec::new(),
            trace_pos: 0,
            rt_schedule: None,
        }
    }

    /// Sets the real-time scheduling outcome recorded in subsequent reports.
    pub fn set_rt_schedule(&mut self, outcome: Option<RtScheduleOutcome>) {
        self.rt_schedule = outcome;
    }

    /// Records a single [`SpanSample`] into span stats and the Chrome Trace window.
    pub fn record_sample(&mut self, sample: SpanSample) {
        let acc = self
            .spans
            .entry(sample.span_id.0)
            .or_insert_with(|| SpanAccumulator::new(sample.span_id));
        acc.record(&sample);

        if self.trace_samples.len() < TRACE_SAMPLE_WINDOW {
            self.trace_samples.push(sample);
        } else {
            self.trace_samples[self.trace_pos] = sample;
            self.trace_pos = (self.trace_pos + 1) % TRACE_SAMPLE_WINDOW;
        }
    }

    /// Records one audio block duration in nanoseconds into the histogram.
    pub fn record_block_duration(&mut self, duration_ns: u64) {
        self.block_histogram.record(duration_ns);
    }

    /// Drains all samples currently available in `consumer`.
    pub fn drain(&mut self, consumer: &mut ProfilerSampleConsumer) {
        while let Some(sample) = consumer.pop() {
            self.record_sample(sample);
        }
    }

    /// Resets all accumulated span stats, trace samples, and histogram counts.
    pub fn reset(&mut self) {
        self.spans.clear();
        self.block_histogram.reset();
        self.trace_samples.clear();
        self.trace_pos = 0;
    }

    /// Builds a [`ProfilerReport`] sorted by `self_ns` descending (tie-broken by `SpanId` ascending).
    #[must_use]
    pub fn report(&self, top_n: usize) -> ProfilerReport {
        let mut hotspots: Vec<SpanStats> =
            self.spans.values().map(SpanAccumulator::to_stats).collect();
        hotspots.sort_by(|a, b| {
            b.self_ns
                .cmp(&a.self_ns)
                .then_with(|| a.span_id.0.cmp(&b.span_id.0))
        });
        if top_n > 0 && hotspots.len() > top_n {
            hotspots.truncate(top_n);
        }
        let gui_frame_count = self
            .spans
            .get(&SPAN_GUI_RENDER_FRAME.0)
            .map_or(0, |s| s.call_count);
        ProfilerReport {
            enabled: is_enabled(),
            dropped_samples: dropped_samples(),
            memory: memory_snapshot(),
            block_histogram: self.block_histogram.clone(),
            gui_frame_count,
            hotspots,
            rt_schedule: self.rt_schedule,
        }
    }

    /// Formats the recent trace window as Chrome Trace Event Format (`ph: "X"`).
    #[must_use]
    pub fn to_chrome_trace_json(&self) -> String {
        let mut out = String::from("{\"traceEvents\":[");
        let len = self.trace_samples.len();
        for i in 0..len {
            let idx = if len < TRACE_SAMPLE_WINDOW {
                i
            } else {
                (self.trace_pos + i) % TRACE_SAMPLE_WINDOW
            };
            let s = &self.trace_samples[idx];
            if i > 0 {
                out.push(',');
            }
            let meta = lookup_span(s.span_id);
            let name = meta.map(|m| m.name).unwrap_or("unknown");
            let cat = meta.map(|m| m.category).unwrap_or("unknown");
            let tid = match s.thread_kind {
                ThreadKind::AudioRealtime => 1,
                ThreadKind::Control => 2,
                ThreadKind::Ui => 3,
                ThreadKind::Other => 4,
            };
            let ts_us = s.start_ns as f64 / 1000.0;
            let dur_us = s.duration_ns as f64 / 1000.0;
            out.push_str("{\"name\":\"");
            push_json_escaped(&mut out, name);
            out.push_str("\",\"cat\":\"");
            push_json_escaped(&mut out, cat);
            let _ = write!(
                out,
                "\",\"ph\":\"X\",\"ts\":{ts_us:.3},\"dur\":{dur_us:.3},\"pid\":1,\"tid\":{tid}}}"
            );
        }
        out.push_str("]}");
        out
    }
}

impl ProfilerReport {
    /// Formats a human-readable summary table of memory, block histogram, and top hotspots.
    #[must_use]
    pub fn to_text_table(&self, top_n: usize) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Profiler: enabled={}, dropped_samples={}",
            self.enabled, self.dropped_samples
        );
        let _ = writeln!(
            out,
            "Memory: live={} B, peak={} B, allocs={}, deallocs={}, reallocs={}, audio_rt_allocs={}, rss={}",
            self.memory.live_bytes,
            self.memory.peak_bytes,
            self.memory.alloc_count,
            self.memory.dealloc_count,
            self.memory.realloc_count,
            self.memory.audio_thread_alloc_count,
            self.memory
                .rss_bytes
                .map_or_else(|| "n/a".to_string(), |v| format!("{v} B"))
        );
        let _ = writeln!(
            out,
            "Blocks: total={}, budget={} ns, p99_upper={} ns, overruns={}",
            self.block_histogram.total_blocks,
            self.block_histogram.budget_ns,
            self.block_histogram.p99_upper_ns(),
            self.block_histogram.overrun_count
        );
        let _ = writeln!(out, "GuiFrames: total={}", self.gui_frame_count);
        match self.rt_schedule {
            Some(rt) => {
                let reason = rt
                    .fallback_reason
                    .map_or_else(|| "none".to_string(), |e| e.to_string());
                let _ = writeln!(
                    out,
                    "RtSchedule: mode={}, fallback={reason}",
                    rt.mode.as_str()
                );
            }
            None => {
                let _ = writeln!(out, "RtSchedule: none");
            }
        }
        let _ = writeln!(
            out,
            "{:<32} {:<12} {:>8} {:>10} {:>10} {:>12} {:>12} {:>10} {:>10} {:>8}",
            "Span",
            "Category",
            "Calls",
            "Calls/Unit",
            "Share(%)",
            "Self(ns)",
            "Total(ns)",
            "p95(ns)",
            "p99(ns)",
            "Allocs"
        );
        let total_self_ns: u64 = self.hotspots.iter().map(|s| s.self_ns).sum();
        let limit = if top_n == 0 {
            self.hotspots.len()
        } else {
            top_n.min(self.hotspots.len())
        };
        for s in &self.hotspots[..limit] {
            let calls_per_unit = self.calls_per_unit(s);
            let share_pct = share_percent(s.self_ns, total_self_ns);
            let share_str = format!("{share_pct:.1}%");
            let _ = writeln!(
                out,
                "{:<32} {:<12} {:>8} {:>10.2} {:>10} {:>12} {:>12} {:>10} {:>10} {:>8}",
                s.name,
                s.category,
                s.call_count,
                calls_per_unit,
                share_str,
                s.self_ns,
                s.total_ns,
                s.p95_ns,
                s.p99_ns,
                s.alloc_count
            );
        }
        out
    }

    /// Serializes the report as compact JSON without external JSON crate dependencies.
    #[must_use]
    pub fn to_json_string(&self) -> String {
        let mut out = String::from("{");
        let _ = write!(
            out,
            "\"enabled\":{},\"dropped_samples\":{},",
            self.enabled, self.dropped_samples
        );
        out.push_str("\"memory\":{");
        let m = &self.memory;
        let _ = write!(
            out,
            "\"alloc_count\":{},\"dealloc_count\":{},\"realloc_count\":{},\"alloc_bytes\":{},\"dealloc_bytes\":{},\"live_bytes\":{},\"peak_bytes\":{},\"audio_thread_alloc_count\":{},\"audio_thread_dealloc_count\":{},\"rss_bytes\":{}",
            m.alloc_count,
            m.dealloc_count,
            m.realloc_count,
            m.alloc_bytes,
            m.dealloc_bytes,
            m.live_bytes,
            m.peak_bytes,
            m.audio_thread_alloc_count,
            m.audio_thread_dealloc_count,
            m.rss_bytes
                .map_or_else(|| "null".to_string(), |v| v.to_string())
        );
        out.push_str("},\"block_histogram\":{");
        out.push_str("\"buckets\":[");
        for (i, b) in self.block_histogram.buckets.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(out, "{b}");
        }
        let _ = write!(
            out,
            "],\"total_blocks\":{},\"budget_ns\":{},\"p99_upper_ns\":{},\"overrun_count\":{}",
            self.block_histogram.total_blocks,
            self.block_histogram.budget_ns,
            self.block_histogram.p99_upper_ns(),
            self.block_histogram.overrun_count
        );
        let _ = write!(out, "}},\"gui_frame_count\":{}", self.gui_frame_count);
        out.push_str(",\"rt_schedule\":");
        match self.rt_schedule {
            Some(rt) => {
                let _ = write!(
                    out,
                    "{{\"mode\":\"{}\",\"fallback_reason\":",
                    rt.mode.as_str()
                );
                match rt.fallback_reason {
                    None => out.push_str("null"),
                    Some(RtScheduleError::UnsupportedPlatform) => {
                        out.push_str("\"unsupported_platform\"")
                    }
                    Some(RtScheduleError::DeviceUnavailable) => {
                        out.push_str("\"device_unavailable\"")
                    }
                    Some(RtScheduleError::PermissionDenied) => {
                        out.push_str("\"permission_denied\"")
                    }
                    Some(RtScheduleError::AlreadyJoined) => out.push_str("\"already_joined\""),
                    Some(RtScheduleError::OsError(code)) => {
                        let _ = write!(out, "{{\"os_error\":{code}}}");
                    }
                }
                out.push('}');
            }
            None => out.push_str("null"),
        }
        let total_self_ns: u64 = self.hotspots.iter().map(|s| s.self_ns).sum();
        out.push_str(",\"hotspots\":[");
        for (i, s) in self.hotspots.iter().enumerate() {
            let calls_per_unit = self.calls_per_unit(s);
            let share_pct = share_percent(s.self_ns, total_self_ns);
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"span_id\":");
            let _ = write!(out, "{}", s.span_id.0);
            out.push_str(",\"name\":\"");
            push_json_escaped(&mut out, &s.name);
            out.push_str("\",\"category\":\"");
            push_json_escaped(&mut out, &s.category);
            let _ = write!(
                out,
                "\",\"call_count\":{},\"calls_per_unit\":{calls_per_unit:.4},\"share_pct\":{share_pct:.4},\"total_ns\":{},\"self_ns\":{},\"min_ns\":{},\"max_ns\":{},\"p95_ns\":{},\"p99_ns\":{},\"alloc_count\":{},\"alloc_bytes\":{}}}",
                s.call_count,
                s.total_ns,
                s.self_ns,
                s.min_ns,
                s.max_ns,
                s.p95_ns,
                s.p99_ns,
                s.alloc_count,
                s.alloc_bytes
            );
        }
        out.push_str("]}");
        out
    }

    fn calls_per_unit(&self, stats: &SpanStats) -> f64 {
        let unit = if stats.category == "gui" {
            self.gui_frame_count
        } else {
            self.block_histogram.total_blocks
        };
        if unit == 0 {
            0.0
        } else {
            stats.call_count as f64 / unit as f64
        }
    }
}

fn share_percent(self_ns: u64, total_self_ns: u64) -> f64 {
    if total_self_ns == 0 {
        0.0
    } else {
        (self_ns as f64 / total_self_ns as f64) * 100.0
    }
}

fn push_json_escaped(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

/// Drains all pending samples from the global static ring into `agg`.
pub fn drain_global_samples(agg: &mut ProfilerAggregator) {
    while let Some(sample) = pop_global_sample() {
        if sample.span_id == crate::profiler::span::SPAN_ENGINE_PROCESS_BLOCK {
            agg.record_block_duration(sample.duration_ns);
        }
        agg.record_sample(sample);
    }
}

/// Clears all pending global samples and resets the dropped-samples counter.
pub fn reset_global_profiler() {
    clear_global_samples();
}
