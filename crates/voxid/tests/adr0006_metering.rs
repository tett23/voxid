use std::f64::consts::PI;

use voxid::metering::{
    BUCKET_FRAMES, CLIP_THRESHOLD_LINEAR, LevelFrame, LevelMeter, METER_FLOOR_DB,
    METER_SAMPLE_RATE_HZ, MeterError, TRUE_PEAK_CLIP_THRESHOLD_LINEAR, linear_to_dbfs,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};
use voxid::ui_state::{ChannelId, WaveformBucket};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn db_to_amp(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

fn sine_frame(sample_index: usize, freq_hz: f64, amp: f64, phase_rad: f64) -> StereoFrame {
    let t = sample_index as f64 / METER_SAMPLE_RATE_HZ as f64;
    let s = (amp * (2.0 * PI * freq_hz * t + phase_rad).sin()) as f32;
    [s, s]
}

fn fade_envelope(index: usize, total: usize, fade_samples: usize) -> f64 {
    if index < fade_samples {
        index as f64 / fade_samples as f64
    } else if index >= total - fade_samples {
        (total - 1 - index) as f64 / fade_samples as f64
    } else {
        1.0
    }
}

#[test]
fn adr0006_i1_silence_yields_floor_and_zero() {
    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let silence = vec![[0.0_f32, 0.0_f32]; METER_SAMPLE_RATE_HZ as usize];
    let mut frames = Vec::new();
    meter.process_frames(&silence, |f| frames.push(*f));

    assert_eq!(frames.len(), 100);
    for f in &frames {
        assert_eq!(f.peak_linear, [0.0, 0.0]);
        assert_eq!(f.rms_linear, [0.0, 0.0]);
        assert_eq!(f.true_peak_dbtp, METER_FLOOR_DB);
        assert_eq!(f.lufs_momentary, METER_FLOOR_DB);
        assert_eq!(f.lufs_short_term, METER_FLOOR_DB);
        assert!(!f.clipped);
    }
}

#[test]
fn adr0006_i2_bucket_count_and_split_invariance() {
    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut out = Vec::new();

    // Empty slice: 0 emits
    meter.process_frames(&[], |f| out.push(*f));
    assert!(out.is_empty());

    // 479 frames: 0 emits
    let f479 = vec![[0.1_f32, -0.1_f32]; 479];
    meter.process_frames(&f479, |f| out.push(*f));
    assert!(out.is_empty());

    // +1 frame (= 480): 1 emit
    meter.process_frames(&[[0.1_f32, -0.1_f32]], |f| out.push(*f));
    assert_eq!(out.len(), 1);

    // 481 frames: 1 more emit (total 2), 1 carried over
    let f481 = vec![[0.2_f32, -0.2_f32]; 481];
    meter.process_frames(&f481, |f| out.push(*f));
    assert_eq!(out.len(), 2);

    // Split invariance for 960 frames: all at once vs 1 + 959
    let signal: Vec<StereoFrame> = (0..960).map(|i| sine_frame(i, 997.0, 0.5, 0.0)).collect();

    let mut m_whole = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut out_whole = Vec::new();
    m_whole.process_frames(&signal, |f| out_whole.push(*f));
    assert_eq!(out_whole.len(), 2);

    let mut m_split = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut out_split = Vec::new();
    m_split.process_frames(&signal[..1], |f| out_split.push(*f));
    m_split.process_frames(&signal[1..], |f| out_split.push(*f));
    assert_eq!(out_split.len(), 2);

    for (a, b) in out_whole.iter().zip(out_split.iter()) {
        assert_eq!(a.seq, b.seq);
        assert_eq!(a.peak_linear[0].to_bits(), b.peak_linear[0].to_bits());
        assert_eq!(a.peak_linear[1].to_bits(), b.peak_linear[1].to_bits());
        assert_eq!(a.rms_linear[0].to_bits(), b.rms_linear[0].to_bits());
        assert_eq!(a.rms_linear[1].to_bits(), b.rms_linear[1].to_bits());
        assert_eq!(a.true_peak_dbtp.to_bits(), b.true_peak_dbtp.to_bits());
        assert_eq!(a.lufs_momentary.to_bits(), b.lufs_momentary.to_bits());
        assert_eq!(a.lufs_short_term.to_bits(), b.lufs_short_term.to_bits());
        assert_eq!(a.clipped, b.clipped);
    }

    // Odd interleaved length returns error and mutates nothing
    let mut m_odd = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut odd_out = Vec::new();
    let err = m_odd
        .process_interleaved(&[0.1, 0.2, 0.3], |f| odd_out.push(*f))
        .unwrap_err();
    assert_eq!(err, MeterError::OddInterleavedLength(3));
    assert!(odd_out.is_empty());
}

#[test]
fn adr0006_i3_rms_peak_true_peak_ordering() {
    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut frames = Vec::with_capacity(BUCKET_FRAMES * 6);

    // 2 buckets of sine
    for i in 0..(BUCKET_FRAMES * 2) {
        frames.push(sine_frame(i, 997.0, 0.6, 0.25));
    }
    // 2 buckets of deterministic white noise (LCG)
    let mut seed: u64 = 0x1234_5678_9abc_def0;
    for _ in 0..(BUCKET_FRAMES * 2) {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let l = (((seed >> 32) as i32) as f32 / i32::MAX as f32) * 0.5;
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let r = (((seed >> 32) as i32) as f32 / i32::MAX as f32) * 0.5;
        frames.push([l, r]);
    }
    // 2 buckets of impulse train
    for i in 0..(BUCKET_FRAMES * 2) {
        let v = if i % 37 == 0 { 0.8 } else { 0.0 };
        frames.push([v, -v * 0.5]);
    }

    let mut out = Vec::new();
    meter.process_frames(&frames, |f| out.push(*f));
    assert_eq!(out.len(), 6);

    for f in &out {
        for c in 0..2 {
            assert!(0.0 <= f.rms_linear[c]);
            assert!(f.rms_linear[c] <= f.peak_linear[c]);
        }
        let max_peak = f.peak_linear[0].max(f.peak_linear[1]);
        assert!(f.true_peak_dbtp >= linear_to_dbfs(max_peak));
    }
}

#[test]
fn adr0006_i4_i5_clip_threshold_and_latch() {
    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut out = Vec::new();

    // 0.98 does not clip under ADR 0049 (-0.1 dBFS threshold)
    let mut b_sub = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES];
    b_sub[10][0] = 0.98;
    meter.process_frames(&b_sub, |f| out.push(*f));
    assert!(!out.last().unwrap().clipped);
    assert!(!meter.clip_latched());

    // -0.1 dBFS (CLIP_THRESHOLD_LINEAR = 0.9885531) clips and latches
    let mut b_pos = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES];
    b_pos[0][0] = CLIP_THRESHOLD_LINEAR;
    meter.process_frames(&b_pos, |f| out.push(*f));
    assert!(out.last().unwrap().clipped);
    assert!(meter.clip_latched());

    // 100 silent buckets: clipped is false, clip_latched stays true
    let silence = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES * 100];
    let mut silent_out = Vec::new();
    meter.process_frames(&silence, |f| silent_out.push(*f));
    assert_eq!(silent_out.len(), 100);
    assert!(silent_out.iter().all(|f| !f.clipped));
    assert!(meter.clip_latched());

    // reset_clip clears latch
    meter.reset_clip();
    assert!(!meter.clip_latched());

    // Negative -0.1 dBFS clips and latches
    let mut b_neg = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES];
    b_neg[5][1] = -CLIP_THRESHOLD_LINEAR;
    meter.process_frames(&b_neg, |f| out.push(*f));
    assert!(out.last().unwrap().clipped);
    assert!(meter.clip_latched());

    meter.reset_clip();
    assert!(!meter.clip_latched());

    // NaN clips and latches
    let mut b_nan = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES];
    b_nan[7][1] = f32::NAN;
    meter.process_frames(&b_nan, |f| out.push(*f));
    assert!(out.last().unwrap().clipped);
    assert!(meter.clip_latched());
}

#[test]
fn adr0049_i1_clip_threshold_and_true_peak_latch() {
    assert_eq!(CLIP_THRESHOLD_LINEAR, 0.988_553_1);
    assert_eq!(TRUE_PEAK_CLIP_THRESHOLD_LINEAR, 1.0);

    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut out = Vec::new();

    // 16-bit PCM max positive value (32767 / 32768) clips and latches
    let mut b_pcm16 = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES];
    b_pcm16[4][0] = 32767.0_f32 / 32768.0_f32;
    meter.process_frames(&b_pcm16, |f| out.push(*f));
    assert!(out.last().unwrap().clipped);
    assert!(meter.clip_latched());
    meter.reset_clip();

    // +/- inf clips and latches
    let mut b_inf = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES];
    b_inf[8][0] = f32::INFINITY;
    meter.process_frames(&b_inf, |f| out.push(*f));
    assert!(out.last().unwrap().clipped);
    assert!(meter.clip_latched());
    meter.reset_clip();

    let mut b_ninf = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES];
    b_ninf[8][1] = f32::NEG_INFINITY;
    meter.process_frames(&b_ninf, |f| out.push(*f));
    assert!(out.last().unwrap().clipped);
    assert!(meter.clip_latched());
    meter.reset_clip();

    // Intersample clip: 12 kHz sine at fs/4 with pi/4 phase has sample peak ~0.742 < 0.98,
    // while 4x oversampled True Peak >= 1.0 (0.0 dBTP).
    let frames: Vec<StereoFrame> = (0..BUCKET_FRAMES * 2)
        .map(|i| sine_frame(i, 12_000.0, 1.05, PI / 4.0))
        .collect();
    let max_sample = frames
        .iter()
        .flat_map(|f| f.iter())
        .map(|s| s.abs())
        .fold(0.0_f32, f32::max);
    assert!(max_sample < 0.98);

    let mut tp_out = Vec::new();
    meter.process_frames(&frames, |f| tp_out.push(*f));
    assert!(
        tp_out.iter().any(|f| f.true_peak_dbtp >= 0.0 && f.clipped),
        "expected intersample True Peak >= 0.0 dBTP to set clipped"
    );
    assert!(meter.clip_latched());
}

#[test]
fn adr0006_i6_non_finite_input_keeps_outputs_finite() {
    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut block = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES];
    block[0] = [f32::NAN, f32::INFINITY];
    block[1] = [f32::NEG_INFINITY, 0.25];

    let mut out = Vec::new();
    meter.process_frames(&block, |f| out.push(*f));
    let sine: Vec<StereoFrame> = (0..BUCKET_FRAMES * 10)
        .map(|i| sine_frame(i, 1000.0, 0.25, 0.0))
        .collect();
    meter.process_frames(&sine, |f| out.push(*f));

    assert_eq!(out.len(), 11);
    assert!(out[0].clipped);
    for f in &out {
        assert!(f.peak_linear[0].is_finite());
        assert!(f.peak_linear[1].is_finite());
        assert!(f.rms_linear[0].is_finite());
        assert!(f.rms_linear[1].is_finite());
        assert!(f.true_peak_dbtp.is_finite());
        assert!(f.lufs_momentary.is_finite());
        assert!(f.lufs_short_term.is_finite());
        assert!(f.true_peak_dbtp >= METER_FLOOR_DB);
        assert!(f.lufs_momentary >= METER_FLOOR_DB);
        assert!(f.lufs_short_term >= METER_FLOOR_DB);
    }
}

#[test]
fn adr0006_i7_a2_processing_performs_zero_heap_allocations() {
    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let frames: Vec<StereoFrame> = (0..BUCKET_FRAMES * 4)
        .map(|i| sine_frame(i, 1000.0, 0.5, 0.0))
        .collect();
    let interleaved: Vec<f32> = frames.iter().flat_map(|f| [f[0], f[1]]).collect();

    let mut count = 0usize;
    let mut last_bucket: Option<WaveformBucket> = None;

    reset_thread_counters();
    set_thread_counting(true);

    meter.process_frames(&frames, |f| {
        count += 1;
        last_bucket = Some(WaveformBucket::from_level_frame(ChannelId(7), f));
    });
    meter
        .process_interleaved(&interleaved, |f| {
            count += 1;
            last_bucket = Some(WaveformBucket::from_level_frame(ChannelId(7), f));
        })
        .unwrap();

    set_thread_counting(false);
    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();

    assert_eq!(count, 8);
    assert!(last_bucket.is_some());
    assert_eq!(allocs, 0);
    assert_eq!(deallocs, 0);
}

#[test]
fn adr0006_i8_ebu3341_cases_1_2_momentary_short_term() {
    // Case 1: -23.0 dBFS 1000 Hz stereo sine for 20 s
    let amp1 = db_to_amp(-23.0);
    let mut meter1 = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut out1 = Vec::new();

    // Boundary check: first 390 ms (39 buckets) -> Momentary window not full yet
    let signal_390ms: Vec<StereoFrame> = (0..(BUCKET_FRAMES * 39))
        .map(|i| sine_frame(i, 1000.0, amp1, 0.0))
        .collect();
    meter1.process_frames(&signal_390ms, |f| out1.push(*f));
    assert_eq!(out1.len(), 39);
    assert!(out1.last().unwrap().lufs_momentary < -23.0);

    // Remainder up to 20 s (2000 buckets total)
    let rest1: Vec<StereoFrame> = ((BUCKET_FRAMES * 39)..(BUCKET_FRAMES * 2000))
        .map(|i| sine_frame(i, 1000.0, amp1, 0.0))
        .collect();
    meter1.process_frames(&rest1, |f| out1.push(*f));
    assert_eq!(out1.len(), 2000);

    for f in &out1[300..] {
        assert!(
            (f.lufs_momentary - (-23.0)).abs() <= 0.1,
            "case 1 momentary={}",
            f.lufs_momentary
        );
        assert!(
            (f.lufs_short_term - (-23.0)).abs() <= 0.1,
            "case 1 short_term={}",
            f.lufs_short_term
        );
    }

    // Case 2: -33.0 dBFS 1000 Hz stereo sine for 20 s
    let amp2 = db_to_amp(-33.0);
    let mut meter2 = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let signal2: Vec<StereoFrame> = (0..(BUCKET_FRAMES * 2000))
        .map(|i| sine_frame(i, 1000.0, amp2, 0.0))
        .collect();
    let mut out2 = Vec::new();
    meter2.process_frames(&signal2, |f| out2.push(*f));
    assert_eq!(out2.len(), 2000);

    for f in &out2[300..] {
        assert!(
            (f.lufs_momentary - (-33.0)).abs() <= 0.1,
            "case 2 momentary={}",
            f.lufs_momentary
        );
        assert!(
            (f.lufs_short_term - (-33.0)).abs() <= 0.1,
            "case 2 short_term={}",
            f.lufs_short_term
        );
    }
}

#[test]
fn adr0006_i9_ebu3341_cases_9_12_window_lengths() {
    let amp_hi = db_to_amp(-20.0);
    let amp_lo = db_to_amp(-30.0);

    // Case 9: 5 pairs of (1.34 s at -20 dBFS, 1.66 s at -30 dBFS)
    let mut meter9 = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut signal9 = Vec::with_capacity(BUCKET_FRAMES * 1500);
    let mut idx = 0usize;
    for _ in 0..5 {
        for _ in 0..(134 * BUCKET_FRAMES) {
            signal9.push(sine_frame(idx, 1000.0, amp_hi, 0.0));
            idx += 1;
        }
        for _ in 0..(166 * BUCKET_FRAMES) {
            signal9.push(sine_frame(idx, 1000.0, amp_lo, 0.0));
            idx += 1;
        }
    }
    let mut out9 = Vec::new();
    meter9.process_frames(&signal9, |f| out9.push(*f));
    assert_eq!(out9.len(), 1500);
    for f in &out9[300..] {
        assert!(
            (f.lufs_short_term - (-23.0)).abs() <= 0.1,
            "case 9 seq={} short_term={}",
            f.seq,
            f.lufs_short_term
        );
    }

    // Case 12: 25 pairs of (0.18 s at -20 dBFS, 0.22 s at -30 dBFS)
    let mut meter12 = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut signal12 = Vec::with_capacity(BUCKET_FRAMES * 1000);
    let mut idx12 = 0usize;
    for _ in 0..25 {
        for _ in 0..(18 * BUCKET_FRAMES) {
            signal12.push(sine_frame(idx12, 1000.0, amp_hi, 0.0));
            idx12 += 1;
        }
        for _ in 0..(22 * BUCKET_FRAMES) {
            signal12.push(sine_frame(idx12, 1000.0, amp_lo, 0.0));
            idx12 += 1;
        }
    }
    let mut out12 = Vec::new();
    meter12.process_frames(&signal12, |f| out12.push(*f));
    assert_eq!(out12.len(), 1000);
    for f in &out12[100..] {
        assert!(
            (f.lufs_momentary - (-23.0)).abs() <= 0.1,
            "case 12 seq={} momentary={}",
            f.seq,
            f.lufs_momentary
        );
    }
}

#[test]
fn adr0006_i10_ebu3341_cases_11_14_live_maxima() {
    // Case 11: Short-term live maxima across i = 0..20
    let mut meter11 = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    for i in 0..20 {
        let lead_silence = vec![[0.0_f32, 0.0_f32]; i * 15 * BUCKET_FRAMES];
        let amp = db_to_amp(-38.0 + i as f64);
        let tone: Vec<StereoFrame> = (0..(300 * BUCKET_FRAMES))
            .map(|n| sine_frame(n, 1000.0, amp, 0.0))
            .collect();
        let trail_silence = vec![[0.0_f32, 0.0_f32]; (300 - i * 15) * BUCKET_FRAMES];

        let mut max_s = METER_FLOOR_DB;
        meter11.process_frames(&lead_silence, |f| max_s = max_s.max(f.lufs_short_term));
        meter11.process_frames(&tone, |f| max_s = max_s.max(f.lufs_short_term));
        meter11.process_frames(&trail_silence, |f| max_s = max_s.max(f.lufs_short_term));

        let expected = -38.0 + i as f32;
        assert!(
            (max_s - expected).abs() <= 0.1,
            "case 11 i={i} max_s={max_s} expected={expected}"
        );
    }

    // Case 14: Momentary live maxima across i = 0..20
    let mut meter14 = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    for i in 0..20 {
        let lead_silence = vec![[0.0_f32, 0.0_f32]; i * 2 * BUCKET_FRAMES];
        let amp = db_to_amp(-38.0 + i as f64);
        let tone: Vec<StereoFrame> = (0..(40 * BUCKET_FRAMES))
            .map(|n| sine_frame(n, 1000.0, amp, 0.0))
            .collect();
        let trail_silence = vec![[0.0_f32, 0.0_f32]; (40 - i * 2) * BUCKET_FRAMES];

        let mut max_m = METER_FLOOR_DB;
        meter14.process_frames(&lead_silence, |f| max_m = max_m.max(f.lufs_momentary));
        meter14.process_frames(&tone, |f| max_m = max_m.max(f.lufs_momentary));
        meter14.process_frames(&trail_silence, |f| max_m = max_m.max(f.lufs_momentary));

        let expected = -38.0 + i as f32;
        assert!(
            (max_m - expected).abs() <= 0.1,
            "case 14 i={i} max_m={max_m} expected={expected}"
        );
    }
}

#[test]
fn adr0006_i11_ebu3341_cases_15_to_19_true_peak() {
    let cases = [
        (15, 48_000.0 / 4.0, 0.50, 0.0_f64, -6.4_f32, -5.8_f32, false),
        (
            16,
            48_000.0 / 4.0,
            0.50,
            45.0_f64,
            -6.4_f32,
            -5.8_f32,
            false,
        ),
        (
            17,
            48_000.0 / 6.0,
            0.50,
            60.0_f64,
            -6.4_f32,
            -5.8_f32,
            false,
        ),
        (
            18,
            48_000.0 / 8.0,
            0.50,
            67.5_f64,
            -6.4_f32,
            -5.8_f32,
            false,
        ),
        (19, 48_000.0 / 4.0, 1.41, 45.0_f64, 2.6_f32, 3.2_f32, true),
    ];

    let total_samples = BUCKET_FRAMES * 20; // 200 ms
    let fade_samples = BUCKET_FRAMES; // 10 ms fade-in & fade-out

    for (id, freq, amp, phase_deg, min_db, max_db, expect_over_zero) in cases {
        let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
        let phase_rad = phase_deg.to_radians();
        let signal: Vec<StereoFrame> = (0..total_samples)
            .map(|i| {
                let env = fade_envelope(i, total_samples, fade_samples);
                sine_frame(i, freq, amp * env, phase_rad)
            })
            .collect();

        let mut max_tp = METER_FLOOR_DB;
        let mut any_clipped = false;
        meter.process_frames(&signal, |f| {
            max_tp = max_tp.max(f.true_peak_dbtp);
            any_clipped |= f.clipped;
        });

        assert!(
            max_tp >= min_db && max_tp <= max_db,
            "case {id}: true_peak_dbtp={max_tp}, expected [{min_db}, {max_db}]"
        );
        if expect_over_zero {
            assert!(
                any_clipped,
                "case {id}: True Peak >= 0 dBTP and sample >= -0.1 dBFS must clip (ADR 0049)"
            );
            assert!(max_tp > 0.0, "case {id}: true peak must exceed 0 dBTP");
        }
    }
}

#[test]
fn adr0006_i12_reset_matches_fresh_meter() {
    let warmup: Vec<StereoFrame> = (0..BUCKET_FRAMES * 15 + 123)
        .map(|i| sine_frame(i, 750.0, 0.9, 0.3))
        .collect();
    let probe: Vec<StereoFrame> = (0..BUCKET_FRAMES * 10)
        .map(|i| sine_frame(i, 1000.0, 0.3, 0.1))
        .collect();

    let mut reused = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    reused.process_frames(&warmup, |_| {});
    reused.reset();
    assert!(!reused.clip_latched());

    let mut out_reused = Vec::new();
    reused.process_frames(&probe, |f| out_reused.push(*f));

    let mut fresh = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut out_fresh = Vec::new();
    fresh.process_frames(&probe, |f| out_fresh.push(*f));

    assert_eq!(out_reused.len(), out_fresh.len());
    for (a, b) in out_reused.iter().zip(out_fresh.iter()) {
        assert_eq!(a.peak_linear, b.peak_linear);
        assert_eq!(a.rms_linear, b.rms_linear);
        assert_eq!(a.true_peak_dbtp.to_bits(), b.true_peak_dbtp.to_bits());
        assert_eq!(a.lufs_momentary.to_bits(), b.lufs_momentary.to_bits());
        assert_eq!(a.lufs_short_term.to_bits(), b.lufs_short_term.to_bits());
        assert_eq!(a.clipped, b.clipped);
    }
}

#[test]
fn adr0006_i13_rejects_non_48k_sample_rates() {
    assert!(LevelMeter::new(48_000).is_ok());
    for rate in [0, 44_100, 47_999, 48_001, 96_000] {
        assert_eq!(
            LevelMeter::new(rate).err(),
            Some(MeterError::UnsupportedSampleRate(rate))
        );
    }
}

#[test]
fn adr0006_i14_seq_increments_across_reset() {
    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let block = vec![[0.1_f32, -0.1_f32]; BUCKET_FRAMES * 3];
    let mut seqs = Vec::new();

    meter.process_frames(&block, |f| seqs.push(f.seq));
    meter.reset();
    meter.process_frames(&block, |f| seqs.push(f.seq));

    assert_eq!(seqs, vec![0, 1, 2, 3, 4, 5]);
}

#[test]
fn adr0006_a2_level_frame_to_waveform_bucket_mapping() {
    let frame = LevelFrame {
        seq: 42,
        peak_linear: [0.75, 0.5],
        rms_linear: [0.4, 0.25],
        true_peak_dbtp: -1.5,
        lufs_momentary: -18.2,
        lufs_short_term: -19.4,
        clipped: true,
    };
    let bucket = WaveformBucket::from_level_frame(ChannelId(9), &frame);

    assert_eq!(bucket.channel_id, ChannelId(9));
    assert_eq!(bucket.seq, 42);
    assert_eq!(bucket.peak_l_linear, 0.75);
    assert_eq!(bucket.peak_r_linear, 0.5);
    assert_eq!(bucket.rms_l_linear, 0.4);
    assert_eq!(bucket.rms_r_linear, 0.25);
    assert_eq!(bucket.true_peak_dbtp, -1.5);
    assert_eq!(bucket.lufs_momentary, -18.2);
    assert!(bucket.clipped);
}
