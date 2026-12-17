//! True Peak FIR threshold gate tests for ADR 0035 (I3, A3)
//! (docs/adr/0035-waveform-column-decimation-and-true-peak-threshold.md).

use std::f32::consts::TAU;

use voxid::metering::{
    BUCKET_FRAMES, BiquadCoefficients, K_WEIGHTING_STAGE1_48K, K_WEIGHTING_STAGE2_48K,
    LOUDNESS_OFFSET_DB, LevelFrame, LevelMeter, METER_FLOOR_DB, METER_SAMPLE_RATE_HZ,
    MOMENTARY_BUCKETS, SHORT_TERM_BUCKETS, TRUE_PEAK_FIR_48K, TRUE_PEAK_GATE_LINEAR,
    linear_to_dbfs,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[derive(Clone, Copy)]
struct RefBiquad {
    c: BiquadCoefficients,
    s1: f64,
    s2: f64,
}

impl RefBiquad {
    const fn new(c: BiquadCoefficients) -> Self {
        Self {
            c,
            s1: 0.0,
            s2: 0.0,
        }
    }

    fn process(&mut self, x: f64) -> f64 {
        let y = self.c.b0 * x + self.s1;
        self.s1 = self.c.b1 * x - self.c.a1 * y + self.s2;
        self.s2 = self.c.b2 * x - self.c.a2 * y;
        y
    }
}

#[derive(Clone, Copy)]
struct RefTruePeak {
    history: [f32; 12],
    position: usize,
    bucket_max: f32,
}

impl RefTruePeak {
    const fn new() -> Self {
        Self {
            history: [0.0; 12],
            position: 0,
            bucket_max: 0.0,
        }
    }

    fn process_sample(&mut self, sample: f32) {
        self.history[self.position] = sample;
        for coeffs in &TRUE_PEAK_FIR_48K {
            let mut acc = 0.0_f32;
            for (tap, &coeff) in coeffs.iter().enumerate() {
                let idx = (self.position + 12 - tap) % 12;
                acc += coeff * self.history[idx];
            }
            self.bucket_max = self.bucket_max.max(acc.abs());
        }
        self.position = (self.position + 1) % 12;
    }

    fn take_bucket_max(&mut self) -> f32 {
        let m = self.bucket_max;
        self.bucket_max = 0.0;
        m
    }
}

#[derive(Clone, Copy)]
struct RefChannel {
    k1: RefBiquad,
    k2: RefBiquad,
    tp: RefTruePeak,
    peak: f32,
    sum_sq: f64,
    k_energy: f64,
}

impl RefChannel {
    const fn new() -> Self {
        Self {
            k1: RefBiquad::new(K_WEIGHTING_STAGE1_48K),
            k2: RefBiquad::new(K_WEIGHTING_STAGE2_48K),
            tp: RefTruePeak::new(),
            peak: 0.0,
            sum_sq: 0.0,
            k_energy: 0.0,
        }
    }

    fn process_sample(&mut self, sample: f32) {
        self.peak = self.peak.max(sample.abs());
        let x = f64::from(sample);
        self.sum_sq += x * x;
        let y1 = self.k1.process(x);
        let y2 = self.k2.process(y1);
        self.k_energy += y2 * y2;
        self.tp.process_sample(sample);
    }

    fn finish_bucket(&mut self) -> (f32, f32, f32, f64) {
        let peak = self.peak;
        let rms = (self.sum_sq / BUCKET_FRAMES as f64).sqrt() as f32;
        let tp = self.tp.take_bucket_max().max(peak);
        let ke = self.k_energy;
        self.peak = 0.0;
        self.sum_sq = 0.0;
        self.k_energy = 0.0;
        (peak, rms, tp, ke)
    }
}

struct RefMeter {
    channels: [RefChannel; 2],
    frames_in_bucket: usize,
    momentary: [f64; MOMENTARY_BUCKETS],
    short_term: [f64; SHORT_TERM_BUCKETS],
    buckets_written: u64,
    next_seq: u64,
}

impl RefMeter {
    fn new() -> Self {
        Self {
            channels: [RefChannel::new(); 2],
            frames_in_bucket: 0,
            momentary: [0.0; MOMENTARY_BUCKETS],
            short_term: [0.0; SHORT_TERM_BUCKETS],
            buckets_written: 0,
            next_seq: 0,
        }
    }

    fn process_frames(&mut self, frames: &[StereoFrame], mut emit: impl FnMut(&LevelFrame)) {
        for &[l, r] in frames {
            let cl = if l.is_finite() { l } else { 0.0 };
            let cr = if r.is_finite() { r } else { 0.0 };
            self.channels[0].process_sample(cl);
            self.channels[1].process_sample(cr);
            self.frames_in_bucket += 1;
            if self.frames_in_bucket == BUCKET_FRAMES {
                let (pl, rl, tpl, kl) = self.channels[0].finish_bucket();
                let (pr, rr, tpr, kr) = self.channels[1].finish_bucket();
                let e = kl + kr;
                self.momentary[(self.buckets_written as usize) % MOMENTARY_BUCKETS] = e;
                self.short_term[(self.buckets_written as usize) % SHORT_TERM_BUCKETS] = e;
                self.buckets_written += 1;
                let m_sum: f64 = self.momentary.iter().sum();
                let s_sum: f64 = self.short_term.iter().sum();
                let m_mean = m_sum / (MOMENTARY_BUCKETS * BUCKET_FRAMES) as f64;
                let s_mean = s_sum / (SHORT_TERM_BUCKETS * BUCKET_FRAMES) as f64;
                let seq = self.next_seq;
                self.next_seq += 1;
                self.frames_in_bucket = 0;
                let frame = LevelFrame {
                    seq,
                    peak_linear: [pl, pr],
                    rms_linear: [rl, rr],
                    true_peak_dbtp: linear_to_dbfs(tpl.max(tpr)),
                    lufs_momentary: energy_to_lufs(m_mean),
                    lufs_short_term: energy_to_lufs(s_mean),
                    clipped: false,
                };
                emit(&frame);
            }
        }
    }
}

fn energy_to_lufs(mean_square: f64) -> f32 {
    if !mean_square.is_finite() || mean_square <= 0.0 {
        return METER_FLOOR_DB;
    }
    ((LOUDNESS_OFFSET_DB + 10.0 * mean_square.log10()) as f32).max(METER_FLOOR_DB)
}

fn sine_block(start_frame: usize, len: usize, amp_l: f32, amp_r: f32) -> Vec<StereoFrame> {
    let freq_l = 997.0_f32;
    let freq_r = 1499.0_f32;
    (0..len)
        .map(|i| {
            let n = (start_frame + i) as f32 / METER_SAMPLE_RATE_HZ as f32;
            [
                amp_l * (TAU * freq_l * n).sin(),
                amp_r * (TAU * freq_r * n).sin(),
            ]
        })
        .collect()
}

fn assert_near(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= 1e-6,
        "{label}: actual={actual} expected={expected} diff={}",
        (actual - expected).abs()
    );
}

#[test]
fn adr0035_i3_a3_true_peak_gate_below_and_above_threshold() {
    assert!((TRUE_PEAK_GATE_LINEAR - 0.25).abs() < f32::EPSILON);

    let mut meter = LevelMeter::new(METER_SAMPLE_RATE_HZ).unwrap();
    let mut reference = RefMeter::new();

    // Prepare blocks outside the 0-alloc measurement window.
    let low_blocks: Vec<Vec<StereoFrame>> = (0..10)
        .map(|b| sine_block(b * BUCKET_FRAMES, BUCKET_FRAMES, 0.1, 0.08))
        .collect();
    let high_blocks: Vec<Vec<StereoFrame>> = (10..20)
        .map(|b| sine_block(b * BUCKET_FRAMES, BUCKET_FRAMES, 0.5, 0.45))
        .collect();
    let low_again_blocks: Vec<Vec<StereoFrame>> = (20..25)
        .map(|b| sine_block(b * BUCKET_FRAMES, BUCKET_FRAMES, 0.12, 0.09))
        .collect();

    let mut actual_frames = Vec::with_capacity(25);
    let mut ref_frames = Vec::with_capacity(25);

    for block in low_blocks
        .iter()
        .chain(high_blocks.iter())
        .chain(low_again_blocks.iter())
    {
        reference.process_frames(block, |f| ref_frames.push(*f));
    }

    reset_thread_counters();
    set_thread_counting(true);
    for block in low_blocks
        .iter()
        .chain(high_blocks.iter())
        .chain(low_again_blocks.iter())
    {
        meter.process_frames(block, |f| actual_frames.push(*f));
    }
    set_thread_counting(false);

    assert_eq!(
        thread_alloc_count(),
        0,
        "LevelMeter::process_frames must perform 0 heap allocations"
    );
    assert_eq!(
        thread_dealloc_count(),
        0,
        "LevelMeter::process_frames must perform 0 heap deallocations"
    );

    assert_eq!(actual_frames.len(), 25);
    assert_eq!(ref_frames.len(), 25);

    for (idx, (act, exp)) in actual_frames.iter().zip(ref_frames.iter()).enumerate() {
        assert_eq!(act.seq, exp.seq, "seq mismatch at bucket {idx}");
        assert_near(act.peak_linear[0], exp.peak_linear[0], "peak_l");
        assert_near(act.peak_linear[1], exp.peak_linear[1], "peak_r");
        assert_near(act.rms_linear[0], exp.rms_linear[0], "rms_l");
        assert_near(act.rms_linear[1], exp.rms_linear[1], "rms_r");
        assert_near(act.lufs_momentary, exp.lufs_momentary, "lufs_momentary");
        assert_near(act.lufs_short_term, exp.lufs_short_term, "lufs_short_term");

        if (10..20).contains(&idx) {
            // Above threshold (>= 0.25): True Peak FIR must match reference within 1e-6.
            assert_near(
                act.true_peak_dbtp,
                exp.true_peak_dbtp,
                "true_peak_dbtp >= 0.25",
            );
        } else {
            // Below threshold (< 0.25): True Peak uses sample_peak directly.
            let expected_sample_tp = linear_to_dbfs(act.peak_linear[0].max(act.peak_linear[1]));
            assert_near(
                act.true_peak_dbtp,
                expected_sample_tp,
                "true_peak_dbtp < 0.25 (sample_peak)",
            );
        }
    }
}
