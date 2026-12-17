//! Integration tests for ADR 0017: embedded profiler and telemetry
//! (docs/adr/0017-embedded-profiler-and-telemetry.md).

use voxid::profiler::{
    BlockTimeHistogram, DEFAULT_SAMPLE_RING_CAPACITY, MAX_CALL_DEPTH, ProfilerAggregator,
    ProfilerSampleRing, SpanId, SpanMeta, SpanSample, ThreadKind, read_process_rss_bytes,
    register_span,
};

#[test]
fn adr0017_i3_nested_spans_compute_self_and_total_time() {
    let parent_id = register_span(SpanMeta {
        id: SpanId(100),
        name: "parent_span",
        category: "test",
    })
    .expect("register parent span");
    let child_id = register_span(SpanMeta {
        id: SpanId(101),
        name: "child_span",
        category: "test",
    })
    .expect("register child span");

    // Simulate nested execution: parent 100 ns containing child 40 ns.
    let child_sample = SpanSample {
        span_id: child_id,
        thread_kind: ThreadKind::Control,
        start_ns: 1_010,
        duration_ns: 40,
        self_ns: 40,
        alloc_count: 0,
        alloc_bytes: 0,
    };
    let parent_sample = SpanSample {
        span_id: parent_id,
        thread_kind: ThreadKind::Control,
        start_ns: 1_000,
        duration_ns: 100,
        self_ns: 60,
        alloc_count: 0,
        alloc_bytes: 0,
    };

    let mut agg = ProfilerAggregator::new(2_666_667);
    agg.record_sample(child_sample);
    agg.record_sample(parent_sample);

    let report = agg.report(10);
    let parent = report
        .hotspots
        .iter()
        .find(|s| s.span_id == parent_id)
        .expect("parent stats");
    let child = report
        .hotspots
        .iter()
        .find(|s| s.span_id == child_id)
        .expect("child stats");

    assert_eq!(parent.total_ns, 100);
    assert_eq!(parent.self_ns, 60);
    assert_eq!(child.total_ns, 40);
    assert_eq!(child.self_ns, 40);

    for stats in &report.hotspots {
        assert!(stats.self_ns <= stats.total_ns);
        assert!(stats.min_ns <= stats.max_ns);
    }

    // Also test runtime nested span stack when profiling feature is active.
    #[cfg(feature = "profiling")]
    {
        use voxid::profiler::{
            drain_global_samples, enter_span, reset_global_profiler, set_enabled,
        };
        reset_global_profiler();
        set_enabled(true);
        {
            let _p = enter_span(parent_id);
            {
                let _c = enter_span(child_id);
                std::hint::black_box(1 + 1);
            }
        }
        set_enabled(false);

        let mut runtime_agg = ProfilerAggregator::new(2_666_667);
        drain_global_samples(&mut runtime_agg);
        let rt_report = runtime_agg.report(10);
        let rt_parent = rt_report
            .hotspots
            .iter()
            .find(|s| s.span_id == parent_id)
            .expect("runtime parent stats");
        let rt_child = rt_report
            .hotspots
            .iter()
            .find(|s| s.span_id == child_id)
            .expect("runtime child stats");
        assert!(rt_parent.self_ns <= rt_parent.total_ns);
        assert!(rt_parent.total_ns >= rt_child.total_ns);
        assert!(rt_child.min_ns <= rt_child.max_ns);
    }
}

#[test]
fn adr0017_i4_depth_and_ring_overflow_drop_without_panic() {
    // Ring overflow test: capacity 4096, 4097th push returns false.
    let (mut producer, mut consumer) = ProfilerSampleRing::new(DEFAULT_SAMPLE_RING_CAPACITY);
    let sample = SpanSample {
        span_id: SpanId(1),
        thread_kind: ThreadKind::AudioRealtime,
        start_ns: 0,
        duration_ns: 10,
        self_ns: 10,
        alloc_count: 0,
        alloc_bytes: 0,
    };

    for i in 0..DEFAULT_SAMPLE_RING_CAPACITY {
        assert!(
            producer.push(sample),
            "push {i} within capacity must succeed"
        );
    }
    assert!(
        !producer.push(sample),
        "4097th push into full ring must return false without blocking"
    );

    let mut popped = 0usize;
    while consumer.pop().is_some() {
        popped += 1;
    }
    assert_eq!(popped, DEFAULT_SAMPLE_RING_CAPACITY);

    // Call stack depth overflow test (32 levels allowed, 33rd dropped without panic).
    #[cfg(feature = "profiling")]
    {
        use voxid::profiler::{dropped_samples, enter_span, reset_global_profiler, set_enabled};
        reset_global_profiler();
        set_enabled(true);
        let mut guards = Vec::with_capacity(MAX_CALL_DEPTH + 1);
        for _ in 0..=MAX_CALL_DEPTH {
            guards.push(enter_span(SpanId(1)));
        }
        drop(guards);
        set_enabled(false);
        assert!(
            dropped_samples() >= 1,
            "exceeding MAX_CALL_DEPTH ({MAX_CALL_DEPTH}) must drop sample and increment dropped_samples"
        );
    }
    let _ = MAX_CALL_DEPTH;
}

#[test]
fn adr0017_i6_block_histogram_counts_overruns_and_totals() {
    let budget_ns = 2_666_667_u64;
    let mut hist = BlockTimeHistogram::new(budget_ns);
    assert_eq!(hist.total_blocks, 0);
    assert_eq!(hist.overrun_count, 0);

    // Exactly at budget: not an overrun.
    hist.record(budget_ns);
    assert_eq!(hist.overrun_count, 0);
    assert_eq!(hist.total_blocks, 1);

    // 1 ns over budget: counts as overrun.
    hist.record(budget_ns + 1);
    assert_eq!(hist.overrun_count, 1);
    assert_eq!(hist.total_blocks, 2);

    // Additional boundary durations across buckets.
    for d in [0, 1, 1_000, 50_000, 500_000, 10_000_000, u64::MAX / 2] {
        hist.record(d);
    }

    let sum_buckets: u64 = hist.buckets.iter().sum();
    assert_eq!(sum_buckets, hist.total_blocks);
    assert_eq!(hist.overrun_count, 3);
}

#[test]
fn adr0017_i7_a1_hotspot_ranking_and_chrome_trace_json() {
    let s_low = register_span(SpanMeta {
        id: SpanId(110),
        name: "low_hotspot",
        category: "dsp",
    })
    .unwrap();
    let s_high = register_span(SpanMeta {
        id: SpanId(111),
        name: "high_hotspot",
        category: "dsp",
    })
    .unwrap();
    let s_tie_a = register_span(SpanMeta {
        id: SpanId(112),
        name: "tie_a",
        category: "dsp",
    })
    .unwrap();
    let s_tie_b = register_span(SpanMeta {
        id: SpanId(113),
        name: "tie_b",
        category: "dsp",
    })
    .unwrap();

    let mut agg = ProfilerAggregator::new(2_666_667);

    // Empty report check
    let empty_report = agg.report(15);
    assert!(empty_report.hotspots.is_empty());
    assert_eq!(empty_report.block_histogram.total_blocks, 0);

    for i in 0..100_u64 {
        agg.record_sample(SpanSample {
            span_id: s_low,
            thread_kind: ThreadKind::AudioRealtime,
            start_ns: i * 1_000,
            duration_ns: 100 + i,
            self_ns: 100 + i,
            alloc_count: 0,
            alloc_bytes: 0,
        });
        agg.record_sample(SpanSample {
            span_id: s_high,
            thread_kind: ThreadKind::AudioRealtime,
            start_ns: i * 1_000 + 200,
            duration_ns: 500 + i,
            self_ns: 500 + i,
            alloc_count: 1,
            alloc_bytes: 64,
        });
    }
    agg.record_sample(SpanSample {
        span_id: s_tie_b,
        thread_kind: ThreadKind::Control,
        start_ns: 10,
        duration_ns: 50,
        self_ns: 50,
        alloc_count: 0,
        alloc_bytes: 0,
    });
    agg.record_sample(SpanSample {
        span_id: s_tie_a,
        thread_kind: ThreadKind::Control,
        start_ns: 20,
        duration_ns: 50,
        self_ns: 50,
        alloc_count: 0,
        alloc_bytes: 0,
    });

    let report = agg.report(10);
    assert_eq!(report.hotspots.len(), 4);
    assert_eq!(report.hotspots[0].span_id, s_high);
    assert_eq!(report.hotspots[1].span_id, s_low);
    // Tie-break by SpanId ascending
    assert_eq!(report.hotspots[2].span_id, s_tie_a);
    assert_eq!(report.hotspots[3].span_id, s_tie_b);

    let high = &report.hotspots[0];
    assert_eq!(high.call_count, 100);
    assert!(high.p95_ns >= high.min_ns && high.p95_ns <= high.max_ns);
    assert!(high.p99_ns >= high.p95_ns && high.p99_ns <= high.max_ns);
    assert_eq!(high.alloc_count, 100);
    assert_eq!(high.alloc_bytes, 6400);

    let text = report.to_text_table(10);
    assert!(text.contains("high_hotspot"));
    assert!(text.contains("low_hotspot"));

    let json = report.to_json_string();
    assert!(json.starts_with('{') && json.ends_with('}'));
    assert!(json.contains("\"hotspots\""));

    let chrome_trace = agg.to_chrome_trace_json();
    assert!(chrome_trace.contains("\"traceEvents\""));
    assert!(chrome_trace.contains("\"ph\":\"X\""));
}

#[test]
fn adr0017_i8_a5_wasm32_targets_build_and_rss_returns_none() {
    let rss = read_process_rss_bytes();
    #[cfg(target_arch = "wasm32")]
    {
        assert_eq!(rss, None, "wasm32 must return None for process RSS");
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        assert!(rss.is_some(), "macos/linux should return Some(rss_bytes)");
        assert!(rss.unwrap() > 0);
    }
}
