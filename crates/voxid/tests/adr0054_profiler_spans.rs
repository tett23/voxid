//! Integration tests for ADR 0054: profiler GUI and granular DSP spans
//! (docs/adr/0054-profiler-gui-and-dsp-granular-spans.md).

use std::collections::BTreeSet;

use voxid::profile_scope;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, set_thread_kind,
    thread_alloc_count, thread_dealloc_count,
};
use voxid::profiler::span::{
    MAX_SPANS, SPAN_DSP_BGM_SE_DECK, SPAN_DSP_DUCKING, SPAN_DSP_NOISE_SUPPRESSOR,
    SPAN_DSP_PARAMETRIC_EQ, SPAN_DSP_VOICE_CONVERSION_STFT, SPAN_DSP_VOICE_ISOLATION,
    SPAN_GUI_RENDER_BGM_SE_DECK, SPAN_GUI_RENDER_EQ_PANEL, SPAN_GUI_RENDER_FRAME,
    SPAN_GUI_RENDER_NODE_EDITOR, SPAN_GUI_RENDER_WAVEFORM, SPAN_GUI_TICK_WAVEFORM, SPAN_ID_COUNT,
};
use voxid::profiler::{
    ProfilerAggregator, SpanId, SpanSample, ThreadKind, drain_global_samples, dropped_samples,
    enter_span, lookup_span, reset_global_profiler, set_enabled,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[test]
fn adr0054_i2_builtin_span_table_covers_gui_and_dsp_spans() {
    assert_eq!(SPAN_ID_COUNT, 29);

    let mut names = BTreeSet::new();
    for raw in 1..SPAN_ID_COUNT {
        let id = SpanId(raw as u16);
        let meta = lookup_span(id).unwrap_or_else(|| panic!("missing builtin span {raw}"));
        assert_eq!(meta.id, id);
        assert!(
            names.insert(meta.name),
            "duplicate builtin span name: {}",
            meta.name
        );
    }

    assert_eq!(lookup_span(SpanId(0)), None);
    assert_eq!(lookup_span(SpanId(MAX_SPANS as u16)), None);

    let expected = [
        (SPAN_GUI_RENDER_FRAME, "VoxidApp::render", "gui"),
        (SPAN_GUI_TICK_WAVEFORM, "VoxidApp::tick_waveform", "gui"),
        (
            SPAN_GUI_RENDER_NODE_EDITOR,
            "VoxidApp::render_node_editor",
            "gui",
        ),
        (
            SPAN_GUI_RENDER_WAVEFORM,
            "VoxidApp::render_waveform_track",
            "gui",
        ),
        (SPAN_GUI_RENDER_EQ_PANEL, "VoxidApp::render_eq_panel", "gui"),
        (
            SPAN_GUI_RENDER_BGM_SE_DECK,
            "VoxidApp::render_bgm_se_deck",
            "gui",
        ),
        (SPAN_DSP_PARAMETRIC_EQ, "DSP::ParametricEq", "dsp"),
        (SPAN_DSP_NOISE_SUPPRESSOR, "DSP::NoiseSuppressor", "dsp"),
        (SPAN_DSP_DUCKING, "DSP::SidechainDucking", "dsp"),
        (
            SPAN_DSP_VOICE_CONVERSION_STFT,
            "DSP::VoiceConversionStft",
            "dsp",
        ),
        (SPAN_DSP_BGM_SE_DECK, "DSP::BgmSeDeck", "dsp"),
        (SPAN_DSP_VOICE_ISOLATION, "DSP::VoiceIsolation", "dsp"),
    ];
    for (id, expected_name, expected_cat) in expected {
        let meta = lookup_span(id).expect("expected span metadata");
        assert_eq!(meta.name, expected_name);
        assert_eq!(meta.category, expected_cat);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn adr0054_i1_i2_concurrent_audio_and_gui_spans_zero_alloc_and_lock_free() {
    // Verify no-op path allocates zero times when profiling is disabled.
    set_enabled(false);
    set_thread_kind(ThreadKind::AudioRealtime);
    reset_thread_counters();
    set_thread_counting(true);
    for _ in 0..1000 {
        profile_scope!(SPAN_DSP_PARAMETRIC_EQ);
    }
    set_thread_counting(false);
    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);
    set_thread_kind(ThreadKind::Other);

    // Concurrent Audio + UI span recording when profiling is enabled.
    reset_global_profiler();
    set_enabled(true);

    let audio_handle = std::thread::spawn(|| {
        set_thread_kind(ThreadKind::AudioRealtime);
        // Warm up thread-local call stack before counting allocations.
        {
            let _warm = enter_span(SPAN_DSP_PARAMETRIC_EQ);
        }
        reset_thread_counters();
        set_thread_counting(true);
        for _ in 0..2000 {
            profile_scope!(SPAN_DSP_PARAMETRIC_EQ);
            {
                profile_scope!(SPAN_DSP_NOISE_SUPPRESSOR);
                std::hint::black_box(1);
            }
        }
        set_thread_counting(false);
        let allocs = thread_alloc_count();
        let deallocs = thread_dealloc_count();
        set_thread_kind(ThreadKind::Other);
        (allocs, deallocs)
    });

    let gui_handle = std::thread::spawn(|| {
        set_thread_kind(ThreadKind::Ui);
        {
            let _warm = enter_span(SPAN_GUI_RENDER_FRAME);
        }
        reset_thread_counters();
        set_thread_counting(true);
        for _ in 0..2000 {
            profile_scope!(SPAN_GUI_RENDER_FRAME);
            {
                profile_scope!(SPAN_GUI_RENDER_NODE_EDITOR);
                std::hint::black_box(2);
            }
        }
        set_thread_counting(false);
        let allocs = thread_alloc_count();
        let deallocs = thread_dealloc_count();
        set_thread_kind(ThreadKind::Other);
        (allocs, deallocs)
    });

    let (audio_allocs, audio_deallocs) = audio_handle.join().expect("audio thread");
    let (gui_allocs, gui_deallocs) = gui_handle.join().expect("gui thread");
    set_enabled(false);

    assert_eq!(audio_allocs, 0, "Audio thread must allocate 0 times");
    assert_eq!(audio_deallocs, 0, "Audio thread must deallocate 0 times");
    assert_eq!(gui_allocs, 0, "GUI thread must allocate 0 times");
    assert_eq!(gui_deallocs, 0, "GUI thread must deallocate 0 times");

    #[cfg(feature = "profiling")]
    {
        let mut agg = ProfilerAggregator::new(2_666_667);
        drain_global_samples(&mut agg);
        let report = agg.report(20);
        assert!(
            report
                .hotspots
                .iter()
                .any(|s| s.span_id == SPAN_DSP_PARAMETRIC_EQ),
            "DSP span must be present in report"
        );
        assert!(
            report
                .hotspots
                .iter()
                .any(|s| s.span_id == SPAN_GUI_RENDER_FRAME),
            "GUI span must be present in report"
        );
        assert!(report.gui_frame_count > 0);
        assert!(dropped_samples() > 0 || report.hotspots.iter().all(|s| s.call_count > 0));
    }
    #[cfg(not(feature = "profiling"))]
    {
        let _ = (dropped_samples(), drain_global_samples);
    }
}

#[test]
fn adr0054_a3_report_includes_audio_gui_hotspots_and_calls_per_unit() {
    let mut agg = ProfilerAggregator::new(2_666_667);
    for _ in 0..10 {
        agg.record_block_duration(100_000);
    }
    for i in 0..5_u64 {
        agg.record_sample(SpanSample {
            span_id: SPAN_DSP_VOICE_CONVERSION_STFT,
            thread_kind: ThreadKind::AudioRealtime,
            start_ns: i * 1_000,
            duration_ns: 20_000,
            self_ns: 20_000,
            alloc_count: 0,
            alloc_bytes: 0,
        });
    }
    for i in 0..4_u64 {
        agg.record_sample(SpanSample {
            span_id: SPAN_GUI_RENDER_FRAME,
            thread_kind: ThreadKind::Ui,
            start_ns: i * 16_000_000,
            duration_ns: 300_000,
            self_ns: 200_000,
            alloc_count: 0,
            alloc_bytes: 0,
        });
        agg.record_sample(SpanSample {
            span_id: SPAN_GUI_RENDER_EQ_PANEL,
            thread_kind: ThreadKind::Ui,
            start_ns: i * 16_000_000 + 10_000,
            duration_ns: 100_000,
            self_ns: 100_000,
            alloc_count: 0,
            alloc_bytes: 0,
        });
    }

    let report = agg.report(20);
    assert_eq!(report.gui_frame_count, 4);
    assert_eq!(report.block_histogram.total_blocks, 10);

    let text = report.to_text_table(20);
    assert!(text.contains("GuiFrames: total=4"), "text:\n{text}");
    assert!(text.contains("Calls/Unit"), "text:\n{text}");
    assert!(text.contains("Share(%)"), "text:\n{text}");
    assert!(text.contains("VoxidApp::render"), "text:\n{text}");
    assert!(text.contains("DSP::VoiceConversionStft"), "text:\n{text}");

    let json = report.to_json_string();
    assert!(json.contains("\"gui_frame_count\":4"), "json:\n{json}");
    assert!(json.contains("\"calls_per_unit\":"), "json:\n{json}");
    assert!(json.contains("\"share_pct\":"), "json:\n{json}");
    assert!(json.contains("VoxidApp::render"));
    assert!(json.contains("DSP::VoiceConversionStft"));
}
