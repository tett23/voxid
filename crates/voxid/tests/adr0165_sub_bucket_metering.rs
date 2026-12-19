//! Sub-bucket (2 ms / 96-frame) metering tests for ADR 0165 (I1, A1)
//! (docs/adr/0165-high-resolution-waveform-zoom-and-detail.md).

use voxid::metering::{
    BUCKET_FRAMES, LevelFrame, LevelMeter, METER_SAMPLE_RATE_HZ, SUB_BUCKET_FRAMES,
    WaveformSubBucket,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_test_signal(len: usize) -> Vec<StereoFrame> {
    (0..len)
        .map(|i| {
            let t = i as f32;
            let l = (t * 0.05).sin() * 0.65;
            let r = (t * 0.037).cos() * 0.45;
            [l, r]
        })
        .collect()
}

fn assert_level_frame_close(got: &LevelFrame, exp: &LevelFrame) {
    assert_eq!(got.seq, exp.seq, "LevelFrame seq must match exactly");
    assert_eq!(
        got.clipped, exp.clipped,
        "LevelFrame clipped must match exactly"
    );
    for c in 0..2 {
        assert!(
            (got.peak_linear[c] - exp.peak_linear[c]).abs() <= 1e-6,
            "peak_linear[{c}] mismatch: got={}, exp={}",
            got.peak_linear[c],
            exp.peak_linear[c]
        );
        assert!(
            (got.rms_linear[c] - exp.rms_linear[c]).abs() <= 1e-6,
            "rms_linear[{c}] mismatch: got={}, exp={}",
            got.rms_linear[c],
            exp.rms_linear[c]
        );
    }
    assert!(
        (got.true_peak_dbtp - exp.true_peak_dbtp).abs() <= 1e-6,
        "true_peak_dbtp mismatch: got={}, exp={}",
        got.true_peak_dbtp,
        exp.true_peak_dbtp
    );
    assert!(
        (got.lufs_momentary - exp.lufs_momentary).abs() <= 1e-6,
        "lufs_momentary mismatch: got={}, exp={}",
        got.lufs_momentary,
        exp.lufs_momentary
    );
    assert!(
        (got.lufs_short_term - exp.lufs_short_term).abs() <= 1e-6,
        "lufs_short_term mismatch: got={}, exp={}",
        got.lufs_short_term,
        exp.lufs_short_term
    );
}

#[test]
fn adr0165_i1_a1_sub_bucket_cadence_equivalence_and_zero_alloc() {
    assert_eq!(SUB_BUCKET_FRAMES, 96);
    assert_eq!(BUCKET_FRAMES, 480);

    // 1. Empty slice emits nothing and allocates nothing.
    {
        let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
        let mut subs = 0usize;
        let mut loud = 0usize;
        reset_thread_counters();
        set_thread_counting(true);
        meter.process_frames_with_sub_buckets(&[], |_| subs += 1, |_| loud += 1);
        set_thread_counting(false);
        assert_eq!(thread_alloc_count(), 0);
        assert_eq!(thread_dealloc_count(), 0);
        assert_eq!(subs, 0);
        assert_eq!(loud, 0);
    }

    // 2. Exactly 96 frames emits 1 sub-bucket, 0 loudness frames, 0 alloc.
    {
        let signal = make_test_signal(SUB_BUCKET_FRAMES);
        let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
        let mut sub_out = [WaveformSubBucket {
            seq: 0,
            peak_linear: [0.0; 2],
            rms_linear: [0.0; 2],
            clipped: false,
        }; 2];
        let mut subs = 0usize;
        let mut loud = 0usize;
        reset_thread_counters();
        set_thread_counting(true);
        meter.process_frames_with_sub_buckets(
            &signal,
            |s| {
                sub_out[subs] = s;
                subs += 1;
            },
            |_| loud += 1,
        );
        set_thread_counting(false);
        assert_eq!(thread_alloc_count(), 0);
        assert_eq!(thread_dealloc_count(), 0);
        assert_eq!(subs, 1);
        assert_eq!(loud, 0);
        assert_eq!(sub_out[0].seq, 0);
        assert!(sub_out[0].peak_linear[0] > 0.0);
        assert!(sub_out[0].rms_linear[0] <= sub_out[0].peak_linear[0]);
    }

    // 3. Exactly 480 frames emits 5 sub-buckets and 1 LevelFrame matching process_frames within 1e-6.
    {
        let signal = make_test_signal(BUCKET_FRAMES);
        let mut ref_meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
        let mut expected = Vec::new();
        ref_meter.process_frames(&signal, |f| expected.push(*f));
        assert_eq!(expected.len(), 1);

        let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
        let mut subs = 0usize;
        let mut got_loud = [expected[0]; 2];
        let mut loud = 0usize;
        reset_thread_counters();
        set_thread_counting(true);
        meter.process_frames_with_sub_buckets(
            &signal,
            |s| {
                assert_eq!(s.seq, subs as u64);
                subs += 1;
            },
            |f| {
                got_loud[loud] = *f;
                loud += 1;
            },
        );
        set_thread_counting(false);
        assert_eq!(thread_alloc_count(), 0);
        assert_eq!(thread_dealloc_count(), 0);
        assert_eq!(subs, 5);
        assert_eq!(loud, 1);
        assert_level_frame_close(&got_loud[0], &expected[0]);
    }

    // 4. Arbitrary chunking (128 frames each) across silent + quiet + loud audio matches process_frames.
    {
        let mut signal = vec![[0.0_f32, 0.0_f32]; 960]; // 2 full silent buckets
        signal.extend(make_test_signal(1_920));
        // Add a clipped spike in the middle of the last segment.
        signal[1_500][0] = 0.995;
        // Include a quiet block below TRUE_PEAK_GATE_LINEAR to exercise FIR gating too.
        signal.extend(vec![[0.05_f32, -0.05_f32]; 960]);
        // Trailing silence to exercise settling + silent skip.
        signal.extend(vec![[0.0_f32, 0.0_f32]; 1_920]);

        let mut ref_meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
        let mut expected = Vec::new();
        for chunk in signal.chunks(128) {
            ref_meter.process_frames(chunk, |f| expected.push(*f));
        }

        let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
        let mut actual_subs = Vec::with_capacity(signal.len() / SUB_BUCKET_FRAMES + 1);
        let mut actual_loud = Vec::with_capacity(expected.len() + 1);
        reset_thread_counters();
        set_thread_counting(true);
        for chunk in signal.chunks(128) {
            meter.process_frames_with_sub_buckets(
                chunk,
                |s| actual_subs.push(s),
                |f| actual_loud.push(*f),
            );
        }
        set_thread_counting(false);
        assert_eq!(thread_alloc_count(), 0);
        assert_eq!(thread_dealloc_count(), 0);

        assert_eq!(actual_subs.len(), signal.len() / SUB_BUCKET_FRAMES);
        assert_eq!(actual_loud.len(), expected.len());
        for (i, sub) in actual_subs.iter().enumerate() {
            assert_eq!(sub.seq, i as u64);
        }
        for (got, exp) in actual_loud.iter().zip(expected.iter()) {
            assert_level_frame_close(got, exp);
        }
        // The clipped sample at frame 1500 falls in sub-bucket 1500 / 96 = 15.
        assert!(actual_subs[1500 / SUB_BUCKET_FRAMES].clipped);
        assert!(!actual_subs[0].clipped);
    }

    // 5. Reset preserves sub-bucket seq continuity and clears partial frame counts.
    {
        let signal = make_test_signal(SUB_BUCKET_FRAMES + 37);
        let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
        let mut seqs = Vec::new();
        meter.process_frames_with_sub_buckets(&signal, |s| seqs.push(s.seq), |_| {});
        assert_eq!(seqs, vec![0]);

        meter.reset();
        let signal2 = make_test_signal(SUB_BUCKET_FRAMES);
        meter.process_frames_with_sub_buckets(&signal2, |s| seqs.push(s.seq), |_| {});
        assert_eq!(seqs, vec![0, 1]);
    }
}
