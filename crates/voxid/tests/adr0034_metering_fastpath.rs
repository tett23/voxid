//! Metering silence fast-path and doubled-ring True Peak tests for ADR 0034
//! (docs/adr/0034-metering-silence-skip-and-waveform-quad-rendering.md).

use std::f32::consts::TAU;

use voxid::metering::{
    BUCKET_FRAMES, BiquadCoefficients, CLIP_THRESHOLD_LINEAR, K_WEIGHTING_STAGE1_48K,
    K_WEIGHTING_STAGE2_48K, LOUDNESS_OFFSET_DB, LevelFrame, LevelMeter, METER_FLOOR_DB,
    METER_SAMPLE_RATE_HZ, MOMENTARY_BUCKETS, SHORT_TERM_BUCKETS, TRUE_PEAK_FIR_48K, linear_to_dbfs,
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
struct RefTruePeakModulo {
    history: [f32; 12],
    position: usize,
    bucket_max: f32,
}

impl RefTruePeakModulo {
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
    tp: RefTruePeakModulo,
    peak: f32,
    sum_sq: f64,
    k_energy: f64,
}

impl RefChannel {
    const fn new() -> Self {
        Self {
            k1: RefBiquad::new(K_WEIGHTING_STAGE1_48K),
            k2: RefBiquad::new(K_WEIGHTING_STAGE2_48K),
            tp: RefTruePeakModulo::new(),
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

struct RefLevelMeter {
    channels: [RefChannel; 2],
    frames_in_bucket: usize,
    momentary: [f64; MOMENTARY_BUCKETS],
    short_term: [f64; SHORT_TERM_BUCKETS],
    buckets_written: u64,
    next_seq: u64,
    clip_in_bucket: bool,
}

impl RefLevelMeter {
    fn new() -> Self {
        Self {
            channels: [RefChannel::new(); 2],
            frames_in_bucket: 0,
            momentary: [0.0; MOMENTARY_BUCKETS],
            short_term: [0.0; SHORT_TERM_BUCKETS],
            buckets_written: 0,
            next_seq: 0,
            clip_in_bucket: false,
        }
    }

    fn process_frames<F: FnMut(&LevelFrame)>(&mut self, frames: &[StereoFrame], mut emit: F) {
        for &frame in frames {
            let mut clean = [0.0_f32; 2];
            for (c, &s) in frame.iter().enumerate() {
                if !s.is_finite() || s.abs() >= CLIP_THRESHOLD_LINEAR {
                    self.clip_in_bucket = true;
                }
                clean[c] = if s.is_finite() { s } else { 0.0 };
            }
            self.channels[0].process_sample(clean[0]);
            self.channels[1].process_sample(clean[1]);
            self.frames_in_bucket += 1;
            if self.frames_in_bucket == BUCKET_FRAMES {
                let (pl, rl, tpl, kl) = self.channels[0].finish_bucket();
                let (pr, rr, tpr, kr) = self.channels[1].finish_bucket();
                let energy = kl + kr;
                let m_idx = (self.buckets_written as usize) % MOMENTARY_BUCKETS;
                let s_idx = (self.buckets_written as usize) % SHORT_TERM_BUCKETS;
                self.momentary[m_idx] = energy;
                self.short_term[s_idx] = energy;
                self.buckets_written += 1;
                let m_mean =
                    self.momentary.iter().sum::<f64>() / (MOMENTARY_BUCKETS * BUCKET_FRAMES) as f64;
                let s_mean = self.short_term.iter().sum::<f64>()
                    / (SHORT_TERM_BUCKETS * BUCKET_FRAMES) as f64;
                let seq = self.next_seq;
                self.next_seq += 1;
                self.frames_in_bucket = 0;
                let clipped = self.clip_in_bucket;
                self.clip_in_bucket = false;

                let to_lufs = |ms: f64| -> f32 {
                    if !ms.is_finite() || ms <= 0.0 {
                        return METER_FLOOR_DB;
                    }
                    let lufs = (LOUDNESS_OFFSET_DB + 10.0 * ms.log10()) as f32;
                    if lufs.is_finite() {
                        lufs.max(METER_FLOOR_DB)
                    } else {
                        METER_FLOOR_DB
                    }
                };
                emit(&LevelFrame {
                    seq,
                    peak_linear: [pl, pr],
                    rms_linear: [rl, rr],
                    true_peak_dbtp: linear_to_dbfs(tpl.max(tpr)),
                    lufs_momentary: to_lufs(m_mean),
                    lufs_short_term: to_lufs(s_mean),
                    clipped,
                });
            }
        }
    }
}

fn assert_frames_close(actual: &[LevelFrame], expected: &[LevelFrame], tol: f32) {
    assert_eq!(
        actual.len(),
        expected.len(),
        "emitted bucket count mismatch"
    );
    for (a, e) in actual.iter().zip(expected.iter()) {
        assert_eq!(a.seq, e.seq, "seq mismatch");
        assert_eq!(a.clipped, e.clipped, "clipped mismatch at seq {}", a.seq);
        for c in 0..2 {
            assert!(
                (a.peak_linear[c] - e.peak_linear[c]).abs() <= tol,
                "peak_linear[{c}] diff at seq {}: {} vs {}",
                a.seq,
                a.peak_linear[c],
                e.peak_linear[c]
            );
            assert!(
                (a.rms_linear[c] - e.rms_linear[c]).abs() <= tol,
                "rms_linear[{c}] diff at seq {}: {} vs {}",
                a.seq,
                a.rms_linear[c],
                e.rms_linear[c]
            );
        }
        assert!(
            (a.true_peak_dbtp - e.true_peak_dbtp).abs() <= tol,
            "true_peak_dbtp diff at seq {}: {} vs {}",
            a.seq,
            a.true_peak_dbtp,
            e.true_peak_dbtp
        );
        assert!(
            (a.lufs_momentary - e.lufs_momentary).abs() <= tol,
            "lufs_momentary diff at seq {}: {} vs {}",
            a.seq,
            a.lufs_momentary,
            e.lufs_momentary
        );
        assert!(
            (a.lufs_short_term - e.lufs_short_term).abs() <= tol,
            "lufs_short_term diff at seq {}: {} vs {}",
            a.seq,
            a.lufs_short_term,
            e.lufs_short_term
        );
    }
}

#[test]
fn adr0034_i1_a1_metering_equivalence_and_zero_alloc() {
    let mut dut = LevelMeter::new(METER_SAMPLE_RATE_HZ).expect("48 kHz supported");
    let mut reference = RefLevelMeter::new();

    let mut dut_frames = Vec::with_capacity(64);
    let mut ref_frames = Vec::with_capacity(64);

    // 1. Empty slice & 1-frame partial bucket checks
    dut.process_frames(&[], |f| dut_frames.push(*f));
    reference.process_frames(&[], |f| ref_frames.push(*f));
    assert!(dut_frames.is_empty());

    let one_frame = [[0.25_f32, -0.125_f32]];
    dut.process_frames(&one_frame, |f| dut_frames.push(*f));
    reference.process_frames(&one_frame, |f| ref_frames.push(*f));
    assert!(dut_frames.is_empty());

    // Complete first bucket with 479 frames of sine wave
    let mut sine_tail = Vec::with_capacity(479);
    for i in 0..479 {
        let t = i as f32 / METER_SAMPLE_RATE_HZ as f32;
        sine_tail.push([
            0.5 * (TAU * 1000.0 * t).sin(),
            0.3 * (TAU * 440.0 * t).cos(),
        ]);
    }
    dut.process_frames(&sine_tail, |f| dut_frames.push(*f));
    reference.process_frames(&sine_tail, |f| ref_frames.push(*f));
    assert_eq!(dut_frames.len(), 1);

    // 2. Step, impulse, and clipping signals
    let mut mixed = Vec::with_capacity(BUCKET_FRAMES * 3 + 17);
    for i in 0..(BUCKET_FRAMES * 3 + 17) {
        let l = if i == 100 {
            1.05
        } else if i % 48 < 24 {
            0.4
        } else {
            -0.4
        };
        let r = if i == 500 { -0.9 } else { 0.2 };
        mixed.push([l, r]);
    }
    dut.process_frames(&mixed, |f| dut_frames.push(*f));
    reference.process_frames(&mixed, |f| ref_frames.push(*f));
    assert_frames_close(&dut_frames, &ref_frames, 1e-6);

    // 3. Reset, then run pure silence & near-silence (<= 1e-7) with zero heap allocations
    dut.reset();
    let mut ref_after_reset = RefLevelMeter::new();
    ref_after_reset.next_seq = dut_frames.len() as u64;

    let silent_zeros = vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES * 4];
    let near_silent = vec![[5e-8_f32, -1e-7_f32]; BUCKET_FRAMES * 2 + 123];
    let interleaved_silent = vec![0.0_f32; BUCKET_FRAMES * 2];

    let mut silent_out = [LevelFrame {
        seq: 0,
        peak_linear: [0.0; 2],
        rms_linear: [0.0; 2],
        true_peak_dbtp: 0.0,
        lufs_momentary: 0.0,
        lufs_short_term: 0.0,
        clipped: false,
    }; 16];
    let mut silent_count = 0_usize;

    reset_thread_counters();
    set_thread_counting(true);

    dut.process_frames(&silent_zeros, |f| {
        silent_out[silent_count] = *f;
        silent_count += 1;
    });
    dut.process_frames(&near_silent, |f| {
        silent_out[silent_count] = *f;
        silent_count += 1;
    });
    dut.process_interleaved(&interleaved_silent, |f| {
        silent_out[silent_count] = *f;
        silent_count += 1;
    })
    .expect("even interleaved length");

    let allocs = thread_alloc_count();
    let deallocs = thread_dealloc_count();
    set_thread_counting(false);

    assert_eq!(allocs, 0, "silence fast-path must perform 0 allocations");
    assert_eq!(
        deallocs, 0,
        "silence fast-path must perform 0 deallocations"
    );

    // 4 + 2 + 1 = 7 complete 480-frame buckets (with 123 frames carried over)
    assert_eq!(silent_count, 7);

    let mut ref_silent_out = Vec::new();
    ref_after_reset.process_frames(&silent_zeros, |f| ref_silent_out.push(*f));
    ref_after_reset.process_frames(&near_silent, |f| ref_silent_out.push(*f));
    ref_after_reset.process_frames(&vec![[0.0_f32, 0.0_f32]; BUCKET_FRAMES], |f| {
        ref_silent_out.push(*f)
    });
    assert_frames_close(&silent_out[..silent_count], &ref_silent_out, 1e-6);

    // 4. Resume active audio immediately after silence fast-path (including partial-bucket carryover)
    let resume_audio: Vec<StereoFrame> = (0..(BUCKET_FRAMES * 2 + 1))
        .map(|i| {
            let t = i as f32 / METER_SAMPLE_RATE_HZ as f32;
            [
                0.6 * (TAU * 997.0 * t).sin(),
                -0.45 * (TAU * 250.0 * t).sin(),
            ]
        })
        .collect();
    let mut dut_resumed = Vec::new();
    let mut ref_resumed = Vec::new();
    dut.process_frames(&resume_audio, |f| dut_resumed.push(*f));
    ref_after_reset.process_frames(&resume_audio, |f| ref_resumed.push(*f));
    assert_frames_close(&dut_resumed, &ref_resumed, 1e-6);
}

#[test]
fn adr0034_i2_a2_true_peak_doubled_ring_matches_modulo_reference() {
    let mut dut = LevelMeter::new(METER_SAMPLE_RATE_HZ).expect("48 kHz supported");
    let mut reference = RefLevelMeter::new();

    // Exercise > 24 samples (multiple ring wraps) with inter-sample peak content (fs/4 + phase offset)
    let mut frames = Vec::with_capacity(BUCKET_FRAMES * 5);
    for i in 0..(BUCKET_FRAMES * 5) {
        let phase = (i as f32) * std::f32::consts::FRAC_PI_2 + 0.37;
        let env = if (i % 100) < 12 { 0.95 } else { 0.25 };
        frames.push([env * phase.sin(), 0.7 * (phase * 0.5).cos()]);
    }

    let mut dut_out = Vec::new();
    let mut ref_out = Vec::new();
    // Feed in irregular chunk sizes to stress ring wrap & bucket boundaries
    for chunk in frames.chunks(37) {
        dut.process_frames(chunk, |f| dut_out.push(*f));
        reference.process_frames(chunk, |f| ref_out.push(*f));
    }

    assert_eq!(dut_out.len(), 5);
    assert_frames_close(&dut_out, &ref_out, 1e-6);
}
