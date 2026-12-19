//! Tests for ADR 0003 (docs/adr/0003-stereo-mixer-routing-and-snapshots.md):
//! stereo mixer, routing engine, DCA groups, and snapshots.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use voxid::mixer::{
    BusId, BusSendConfig, ConversionStage, DcaGroupConfig, EngineSettings, GroupId,
    InputChannelConfig, InputId, MIN_MIXER_CHANNELS, MixerEngine, MixerError, MixerSnapshot,
    OutputBusConfig, SendTap, SoloMode, StereoFrame, db_to_linear, pan_gains,
};

const EPS: f32 = 1e-5;

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() <= EPS
}

fn assert_frame(actual: StereoFrame, expected: StereoFrame) {
    assert!(
        approx(actual[0], expected[0]) && approx(actual[1], expected[1]),
        "expected {expected:?}, got {actual:?}"
    );
}

fn send(bus: u32, level_db: f32, tap: SendTap) -> BusSendConfig {
    BusSendConfig {
        bus_id: BusId(bus),
        level_db,
        tap,
    }
}

fn input_with_send(id: u32, bus: u32, tap: SendTap) -> InputChannelConfig {
    let mut input = InputChannelConfig::new(InputId(id), format!("in{id}"));
    input.sends.insert(BusId(bus), send(bus, 0.0, tap));
    input
}

/// `inputs` inputs and `buses` buses; input `i` sends post-fader at 0 dB to
/// bus `i % buses` when there is at least one bus.
fn routed_snapshot(inputs: u32, buses: u32) -> MixerSnapshot {
    let mut snapshot = MixerSnapshot::new("routed");
    snapshot.buses = (0..buses)
        .map(|b| OutputBusConfig::new(BusId(b), format!("bus{b}")))
        .collect();
    snapshot.inputs = (0..inputs)
        .map(|i| {
            if buses == 0 {
                InputChannelConfig::new(InputId(i), format!("in{i}"))
            } else {
                input_with_send(i, i % buses, SendTap::PostFader)
            }
        })
        .collect();
    snapshot
}

fn engine_with(snapshot: &MixerSnapshot) -> MixerEngine {
    let mut engine = MixerEngine::new(EngineSettings::default()).expect("engine");
    engine.apply_snapshot(snapshot).expect("apply");
    engine
}

fn constant(value: StereoFrame, frames: usize) -> Vec<StereoFrame> {
    vec![value; frames]
}

fn impulse(frames: usize) -> Vec<StereoFrame> {
    let mut block = vec![[0.0, 0.0]; frames];
    block[0] = [1.0, 1.0];
    block
}

fn ramp(frames: usize, seed: f32) -> Vec<StereoFrame> {
    (0..frames)
        .map(|n| {
            let t = n as f32 * 0.01 + seed;
            [t.sin() * 0.5, (t * 1.3).cos() * 0.4]
        })
        .collect()
}

fn run(engine: &mut MixerEngine, blocks: &[Vec<StereoFrame>], frames: usize) -> usize {
    let refs: Vec<&[StereoFrame]> = blocks.iter().map(|b| b.as_slice()).collect();
    engine.process(&refs, frames)
}

fn bus(engine: &MixerEngine, id: u32) -> Vec<StereoFrame> {
    engine.bus_output(BusId(id)).expect("bus exists").to_vec()
}

fn all_finite(frames: &[StereoFrame]) -> bool {
    frames.iter().all(|f| f[0].is_finite() && f[1].is_finite())
}

fn is_silent(frames: &[StereoFrame]) -> bool {
    frames.iter().all(|f| f[0] == 0.0 && f[1] == 0.0)
}

fn center() -> (f32, f32) {
    pan_gains(0.0)
}

#[test]
fn adr0003_i1_processes_ten_plus_inputs_and_buses_with_finite_output() {
    assert_eq!(MIN_MIXER_CHANNELS, 10);
    let frames = 256;
    for (inputs, buses) in [(0u32, 0u32), (1, 1), (10, 10), (16, 12)] {
        let mut snapshot = routed_snapshot(inputs, buses);
        for (i, input) in snapshot.inputs.iter_mut().enumerate() {
            input.gain_db = -(i as f32);
            input.pan = i as f32 * 12.0 - 90.0;
        }
        let mut engine = engine_with(&snapshot);
        let blocks: Vec<Vec<StereoFrame>> = (0..inputs).map(|i| ramp(frames, i as f32)).collect();

        assert_eq!(run(&mut engine, &blocks, frames), frames);
        assert_eq!(engine.monitor_output().len(), frames);
        assert!(all_finite(engine.monitor_output()));
        for b in 0..buses {
            let out = bus(&engine, b);
            assert_eq!(out.len(), frames);
            assert!(all_finite(&out), "{inputs}x{buses} bus {b}");
        }
        if inputs == 0 {
            assert!(is_silent(engine.monitor_output()));
        }
        // Every input reaches its own bus without loss.
        for i in 0..inputs {
            let b = i % buses;
            let expected: Vec<StereoFrame> = (0..frames)
                .map(|n| {
                    (0..inputs)
                        .filter(|j| j % buses == b)
                        .map(|j| {
                            let (l, r) = pan_gains(j as f32 * 12.0 - 90.0);
                            let g = db_to_linear(-(j as f32));
                            let x = blocks[j as usize][n];
                            [x[0] * g * l, x[1] * g * r]
                        })
                        .fold([0.0, 0.0], |acc, f| [acc[0] + f[0], acc[1] + f[1]])
                })
                .collect();
            let out = bus(&engine, b);
            for n in 0..frames {
                assert_frame(out[n], expected[n]);
            }
        }
    }
}

#[test]
fn adr0003_i2_phase_invert_negates_signal() {
    let frames = 512;
    let output = |phase_invert: bool| {
        let mut snapshot = routed_snapshot(1, 2);
        let input = &mut snapshot.inputs[0];
        input.phase_invert = phase_invert;
        input.gain_db = -3.0;
        input.pan = 30.0;
        input.delay_ms = 1.0;
        input
            .sends
            .insert(BusId(1), send(1, -2.0, SendTap::PreFader));
        let mut engine = engine_with(&snapshot);
        run(&mut engine, &[ramp(frames, 0.3)], frames);
        (bus(&engine, 0), bus(&engine, 1))
    };
    let (post_normal, pre_normal) = output(false);
    let (post_inverted, pre_inverted) = output(true);
    assert!(post_normal.iter().any(|f| f[0] != 0.0));
    for n in 0..frames {
        assert_frame(post_inverted[n], [-post_normal[n][0], -post_normal[n][1]]);
        assert_frame(pre_inverted[n], [-pre_normal[n][0], -pre_normal[n][1]]);
    }
}

#[test]
fn adr0168_i1_pan_gains_bounded_and_peak_unity() {
    for step in 0..=600 {
        let pan = -150.0 + step as f32 * 0.5;
        let (l, r) = pan_gains(pan);
        assert!(
            l.is_finite() && r.is_finite(),
            "pan {pan}: non-finite ({l}, {r})"
        );
        assert!(
            (0.0..=1.0).contains(&l),
            "pan {pan}: left {l} out of [0, 1]"
        );
        assert!(
            (0.0..=1.0).contains(&r),
            "pan {pan}: right {r} out of [0, 1]"
        );
        assert_eq!(l.max(r), 1.0, "pan {pan}: max({l}, {r}) != 1.0");
    }
    for special in [f32::NAN, f32::NEG_INFINITY, f32::INFINITY] {
        let (l, r) = pan_gains(special);
        assert!(
            l.is_finite() && r.is_finite(),
            "pan {special}: non-finite ({l}, {r})"
        );
        assert!(
            (0.0..=1.0).contains(&l),
            "pan {special}: left {l} out of [0, 1]"
        );
        assert!(
            (0.0..=1.0).contains(&r),
            "pan {special}: right {r} out of [0, 1]"
        );
        assert_eq!(l.max(r), 1.0, "pan {special}: max({l}, {r}) != 1.0");
    }
}

#[test]
fn adr0168_i2_center_and_nan_return_exact_unity() {
    let one_bits = 1.0_f32.to_bits();
    for pan in [0.0_f32, -0.0_f32, f32::NAN] {
        let (l, r) = pan_gains(pan);
        assert_eq!(
            (l.to_bits(), r.to_bits()),
            (one_bits, one_bits),
            "pan {pan}: expected exact (1.0, 1.0), got ({l}, {r})"
        );
    }
}

#[test]
fn adr0168_i3_hard_pan_clamping_and_monotonicity() {
    let zero_bits = 0.0_f32.to_bits();
    let one_bits = 1.0_f32.to_bits();
    for pan in [-150.0_f32, f32::NEG_INFINITY, -100.0_f32] {
        let (l, r) = pan_gains(pan);
        assert_eq!(
            (l.to_bits(), r.to_bits()),
            (one_bits, zero_bits),
            "pan {pan}: expected exact (1.0, 0.0), got ({l}, {r})"
        );
    }
    for pan in [100.0_f32, 150.0_f32, f32::INFINITY] {
        let (l, r) = pan_gains(pan);
        assert_eq!(
            (l.to_bits(), r.to_bits()),
            (zero_bits, one_bits),
            "pan {pan}: expected exact (0.0, 1.0), got ({l}, {r})"
        );
    }
    let (l_neg50, r_neg50) = pan_gains(-50.0);
    assert!((l_neg50 - 1.0).abs() <= 1e-6 && (r_neg50 - 0.5).abs() <= 1e-6);
    let (l_pos50, r_pos50) = pan_gains(50.0);
    assert!((l_pos50 - 0.5).abs() <= 1e-6 && (r_pos50 - 1.0).abs() <= 1e-6);

    let mut prev = pan_gains(-100.0);
    for step in 1..=400 {
        let pan = -100.0 + step as f32 * 0.5;
        let curr = pan_gains(pan);
        assert!(
            curr.0 <= prev.0,
            "left gain must be monotonically non-increasing at pan {pan}: {} > {}",
            curr.0,
            prev.0
        );
        assert!(
            curr.1 >= prev.1,
            "right gain must be monotonically non-decreasing at pan {pan}: {} < {}",
            curr.1,
            prev.1
        );
        prev = curr;
    }
}

#[test]
fn adr0168_i4_pan_gains_symmetry() {
    for step in 0..=400 {
        let pan = -100.0 + step as f32 * 0.5;
        let (l1, r1) = pan_gains(pan);
        let (l2, r2) = pan_gains(-pan);
        assert!(
            (l1 - r2).abs() <= 1e-6 && (r1 - l2).abs() <= 1e-6,
            "pan {pan}: ({l1}, {r1}) vs ({l2}, {r2})"
        );
    }
}

#[test]
fn adr0003_i4_mute_and_disable_silence_input_and_group() {
    let frames = 128;
    let base = || {
        let mut snapshot = routed_snapshot(2, 2);
        snapshot.groups = vec![DcaGroupConfig::new(GroupId(0), "g0")];
        for input in &mut snapshot.inputs {
            input.sends.clear();
            input
                .sends
                .insert(BusId(0), send(0, 0.0, SendTap::PostFader));
            input
                .sends
                .insert(BusId(1), send(1, 0.0, SendTap::PreFader));
        }
        snapshot.inputs[0].group_id = Some(GroupId(0));
        snapshot.inputs[0].solo = SoloMode::Afl;
        snapshot
    };
    type SnapshotMutator = (&'static str, fn(&mut MixerSnapshot));
    let cases: [SnapshotMutator; 4] = [
        ("input muted", |s| s.inputs[0].muted = true),
        ("input disabled", |s| s.inputs[0].enabled = false),
        ("group muted", |s| s.groups[0].muted = true),
        ("group disabled", |s| s.groups[0].enabled = false),
    ];
    for (label, change) in cases {
        let mut snapshot = base();
        change(&mut snapshot);
        let mut engine = engine_with(&snapshot);
        // Only input 0 carries a signal.
        run(
            &mut engine,
            &[ramp(frames, 0.1), constant([0.0, 0.0], frames)],
            frames,
        );
        assert!(is_silent(&bus(&engine, 0)), "{label}: post-fader bus");
        assert!(is_silent(&bus(&engine, 1)), "{label}: pre-fader bus");
        assert!(is_silent(engine.monitor_output()), "{label}: AFL monitor");
    }
    // Sanity check: the same configuration without the change is audible.
    let mut engine = engine_with(&base());
    run(
        &mut engine,
        &[ramp(frames, 0.1), constant([0.0, 0.0], frames)],
        frames,
    );
    assert!(!is_silent(&bus(&engine, 0)));
    assert!(!is_silent(&bus(&engine, 1)));
}

struct HalveStage {
    calls: Arc<AtomicUsize>,
}

impl ConversionStage for HalveStage {
    fn process(&mut self, _input: InputId, block: &mut [StereoFrame]) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        block.iter_mut().for_each(|f| *f = [f[0] * 0.5, f[1] * 0.5]);
    }
}

#[test]
fn adr0003_i5_conversion_bypass_skips_stage() {
    let frames = 64;
    let source = ramp(frames, 0.7);
    let (l, r) = center();
    for bypass in [true, false] {
        let mut snapshot = routed_snapshot(1, 1);
        snapshot.inputs[0].conversion_bypass = bypass;
        let mut engine = engine_with(&snapshot);
        let calls = Arc::new(AtomicUsize::new(0));
        assert!(
            engine
                .set_conversion_stage(Some(Box::new(HalveStage {
                    calls: Arc::clone(&calls),
                })))
                .is_none()
        );
        run(&mut engine, std::slice::from_ref(&source), frames);
        let out = bus(&engine, 0);
        let factor = if bypass { 1.0 } else { 0.5 };
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(!bypass));
        for n in 0..frames {
            assert_frame(
                out[n],
                [source[n][0] * factor * l, source[n][1] * factor * r],
            );
        }
    }
}

fn impulse_position(out: &[StereoFrame]) -> Option<usize> {
    out.iter().position(|f| f[0] != 0.0)
}

#[test]
fn adr0003_i6_delay_offset_shifts_impulse_by_expected_samples() {
    let frames = 1024;
    for (delay_ms, expected) in [
        (0.0f32, 0usize),
        (0.01, 0),
        (0.03, 1),
        (0.5, 24),
        (1.0, 48),
        (10.0, 480),
    ] {
        let mut snapshot = routed_snapshot(1, 1);
        snapshot.inputs[0].delay_ms = delay_ms;
        let mut engine = engine_with(&snapshot);
        run(&mut engine, &[impulse(frames)], frames);
        let out = bus(&engine, 0);
        assert_eq!(impulse_position(&out), Some(expected), "{delay_ms} ms");
        assert_eq!(out.iter().filter(|f| f[0] != 0.0).count(), 1);
    }

    // The delay line carries the impulse across blocks.
    let mut snapshot = routed_snapshot(1, 1);
    snapshot.inputs[0].delay_ms = 10.0;
    let mut engine = engine_with(&snapshot);
    run(&mut engine, &[impulse(256)], 256);
    assert!(is_silent(&bus(&engine, 0)));
    run(&mut engine, &[constant([0.0, 0.0], 256)], 256);
    assert_eq!(impulse_position(&bus(&engine, 0)), Some(480 - 256));

    // Negative, non-finite, and too long delays are rejected.
    for bad in [-1.0f32, f32::NAN, f32::INFINITY] {
        let mut snapshot = routed_snapshot(1, 1);
        snapshot.inputs[0].delay_ms = bad;
        assert!(matches!(
            snapshot.validate(),
            Err(MixerError::InvalidDelayMs(_))
        ));
        let mut engine = MixerEngine::new(EngineSettings::default()).unwrap();
        assert!(matches!(
            engine.apply_snapshot(&snapshot),
            Err(MixerError::InvalidDelayMs(_))
        ));
    }
    let mut snapshot = routed_snapshot(1, 1);
    snapshot.inputs[0].delay_ms = EngineSettings::default().max_delay_ms + 1.0;
    assert_eq!(snapshot.validate(), Ok(()));
    let mut engine = MixerEngine::new(EngineSettings::default()).unwrap();
    assert!(matches!(
        engine.apply_snapshot(&snapshot),
        Err(MixerError::InvalidDelayMs(_))
    ));
    snapshot.inputs[0].delay_ms = EngineSettings::default().max_delay_ms;
    assert_eq!(engine.apply_snapshot(&snapshot), Ok(()));

    assert!(matches!(
        MixerEngine::new(EngineSettings {
            sample_rate: 0,
            ..EngineSettings::default()
        }),
        Err(MixerError::InvalidSampleRate(0))
    ));
}

#[test]
fn adr0003_i7_dca_group_master_gain_preserves_member_fader() {
    assert!(approx(db_to_linear(0.0), 1.0));
    assert!((db_to_linear(-6.020_6) - 0.5).abs() <= 1e-4);
    assert_eq!(db_to_linear(f32::NEG_INFINITY), 0.0);

    let frames = 64;
    let source = ramp(frames, 0.2);
    let mut grouped = routed_snapshot(1, 1);
    grouped.groups = vec![DcaGroupConfig {
        master_gain_db: -6.0,
        ..DcaGroupConfig::new(GroupId(3), "vocals")
    }];
    grouped.inputs[0].group_id = Some(GroupId(3));
    grouped.inputs[0].gain_db = -4.0;

    let mut ungrouped = routed_snapshot(1, 1);
    ungrouped.inputs[0].gain_db = -10.0;

    let mut engine = engine_with(&grouped);
    run(&mut engine, std::slice::from_ref(&source), frames);
    let grouped_out = bus(&engine, 0);
    let mut reference = engine_with(&ungrouped);
    run(&mut reference, std::slice::from_ref(&source), frames);
    let reference_out = bus(&reference, 0);
    let (l, r) = center();
    let g = db_to_linear(-10.0);
    for n in 0..frames {
        assert_frame(grouped_out[n], reference_out[n]);
        assert_frame(grouped_out[n], [source[n][0] * g * l, source[n][1] * g * r]);
    }

    // Changing the group master gain keeps the member fader setting.
    grouped.groups[0].master_gain_db = 2.0;
    engine.apply_snapshot(&grouped).unwrap();
    assert_eq!(engine.snapshot().inputs[0].gain_db, -4.0);
    run(&mut engine, std::slice::from_ref(&source), frames);
    let out = bus(&engine, 0);
    let g = db_to_linear(-2.0);
    for n in 0..frames {
        assert_frame(out[n], [source[n][0] * g * l, source[n][1] * g * r]);
    }
}

#[test]
fn adr0003_i8_pre_and_post_fader_sends_respond_correctly() {
    let frames = 64;
    let source = ramp(frames, 0.9);
    let base = {
        let mut snapshot = routed_snapshot(1, 2);
        snapshot.groups = vec![DcaGroupConfig::new(GroupId(0), "g")];
        let input = &mut snapshot.inputs[0];
        input.group_id = Some(GroupId(0));
        input.pan = -40.0;
        input.sends.clear();
        input
            .sends
            .insert(BusId(0), send(0, -1.0, SendTap::PreFader));
        input
            .sends
            .insert(BusId(1), send(1, -1.0, SendTap::PostFader));
        snapshot
    };
    let render = |snapshot: &MixerSnapshot| {
        let mut engine = engine_with(snapshot);
        run(&mut engine, std::slice::from_ref(&source), frames);
        (bus(&engine, 0), bus(&engine, 1))
    };
    let (pre_base, post_base) = render(&base);
    // The pre-fader send is the unpanned signal at the send level.
    let s = db_to_linear(-1.0);
    for n in 0..frames {
        assert_frame(pre_base[n], [source[n][0] * s, source[n][1] * s]);
    }

    let mut input_gain = base.clone();
    input_gain.inputs[0].gain_db = -12.0;
    let mut group_gain = base.clone();
    group_gain.groups[0].master_gain_db = -12.0;
    for changed in [input_gain, group_gain] {
        let (pre, post) = render(&changed);
        let g = db_to_linear(-12.0);
        for n in 0..frames {
            assert_frame(pre[n], pre_base[n]);
            assert_frame(post[n], [post_base[n][0] * g, post_base[n][1] * g]);
        }
    }

    let mut muted = base.clone();
    muted.inputs[0].muted = true;
    let (_, post) = render(&muted);
    assert!(is_silent(&post));
}

fn rich_snapshot(inputs: u32, buses: u32) -> MixerSnapshot {
    let mut snapshot = MixerSnapshot::new("live show");
    snapshot.monitor_device = Some("Headphones".to_string());
    snapshot.groups = vec![
        DcaGroupConfig {
            collapsed: true,
            solo: true,
            master_gain_db: -3.3,
            ..DcaGroupConfig::new(GroupId(7), "voices")
        },
        DcaGroupConfig {
            enabled: false,
            muted: true,
            master_gain_db: 0.1,
            ..DcaGroupConfig::new(GroupId(2), "music")
        },
    ];
    snapshot.buses = (0..buses)
        .map(|b| OutputBusConfig {
            master_gain_db: -(b as f32) * 0.5,
            muted: b % 4 == 3,
            monitor: b == 0,
            ..OutputBusConfig::new(BusId(b + 100), format!("bus {b}"))
        })
        .collect();
    snapshot.inputs = (0..inputs)
        .rev()
        .map(|i| {
            let mut input = InputChannelConfig::new(InputId(i * 2), format!("input {i}"));
            input.gain_db = i as f32 * -1.25;
            input.enabled = i % 5 != 4;
            input.muted = i % 3 == 2;
            input.solo = [SoloMode::Off, SoloMode::Pfl, SoloMode::Afl][i as usize % 3];
            input.phase_invert = i % 2 == 1;
            input.delay_ms = i as f32 * 0.75;
            input.conversion_bypass = i % 4 == 0;
            input.pan = i as f32 * 17.5 - 100.0;
            input.group_id = [None, Some(GroupId(7)), Some(GroupId(2))][i as usize % 3];
            for b in (0..buses).filter(|b| (b + i) % 3 != 0) {
                let tap = if b % 2 == 0 {
                    SendTap::PreFader
                } else {
                    SendTap::PostFader
                };
                input
                    .sends
                    .insert(BusId(b + 100), send(b + 100, -(b as f32) * 0.3, tap));
            }
            input
        })
        .collect();
    snapshot
}

#[test]
fn adr0003_i9_snapshot_plaintext_roundtrip() {
    let snapshot = rich_snapshot(12, 11);
    assert_eq!(snapshot.validate(), Ok(()));
    let text = snapshot.to_plaintext().expect("serialize");
    assert_eq!(text, snapshot.to_plaintext().unwrap(), "deterministic");
    let restored = MixerSnapshot::from_plaintext(&text).expect("parse");
    assert_eq!(restored, snapshot);
    assert!(text.contains("monitor_device = \"Headphones\""));

    let empty = MixerSnapshot::new("empty");
    let restored = MixerSnapshot::from_plaintext(&empty.to_plaintext().unwrap()).unwrap();
    assert_eq!(restored, empty);
    let mut engine = engine_with(&restored);
    assert_eq!(run(&mut engine, &[], 32), 32);
    assert!(is_silent(engine.monitor_output()));

    assert!(matches!(
        MixerSnapshot::from_plaintext("version = \"x\""),
        Err(MixerError::SerializationError(_))
    ));
}

#[test]
fn adr0003_i10_apply_snapshot_replaces_state_atomically() {
    let frames = 1024;
    let first = rich_snapshot(12, 11);
    let mut engine = engine_with(&first);
    assert_eq!(engine.snapshot(), &first);
    let blocks: Vec<Vec<StereoFrame>> = (0..12).map(|_| impulse(frames)).collect();
    // Only part of the delayed impulses leave the delay lines here.
    run(&mut engine, &blocks, 4);

    let mut second = routed_snapshot(3, 2);
    second.name = "second".to_string();
    engine.apply_snapshot(&second).unwrap();
    assert_eq!(engine.snapshot(), &second);
    assert!(engine.bus_output(BusId(100)).is_none());
    let silence: Vec<Vec<StereoFrame>> = (0..3).map(|_| constant([0.0, 0.0], frames)).collect();
    run(&mut engine, &silence, frames);
    assert!(is_silent(&bus(&engine, 0)));
    assert!(is_silent(&bus(&engine, 1)));
    assert!(is_silent(engine.monitor_output()));

    // Invalid snapshots are rejected and leave the state unchanged.
    let mut unknown_group = second.clone();
    unknown_group.inputs[1].group_id = Some(GroupId(9));
    let mut unknown_bus = second.clone();
    unknown_bus.inputs[2]
        .sends
        .insert(BusId(5), send(5, 0.0, SendTap::PostFader));
    let mut duplicate_input = second.clone();
    duplicate_input.inputs[1].id = InputId(0);
    let mut duplicate_bus = second.clone();
    duplicate_bus.buses[1].id = BusId(0);
    let mut duplicate_group = second.clone();
    duplicate_group.groups = vec![
        DcaGroupConfig::new(GroupId(1), "a"),
        DcaGroupConfig::new(GroupId(1), "b"),
    ];
    let cases = [
        (
            unknown_group,
            MixerError::UnknownGroupReference {
                input_id: InputId(1),
                group_id: GroupId(9),
            },
        ),
        (
            unknown_bus,
            MixerError::UnknownBusReference {
                input_id: InputId(2),
                bus_id: BusId(5),
            },
        ),
        (duplicate_input, MixerError::DuplicateInputId(InputId(0))),
        (duplicate_bus, MixerError::DuplicateBusId(BusId(0))),
        (duplicate_group, MixerError::DuplicateGroupId(GroupId(1))),
    ];
    for (snapshot, error) in cases {
        assert_eq!(snapshot.validate(), Err(error.clone()));
        assert_eq!(engine.apply_snapshot(&snapshot), Err(error.clone()));
        assert_eq!(engine.snapshot(), &second);
        let text = toml_without_validation(&snapshot);
        assert_eq!(MixerSnapshot::from_plaintext(&text), Err(error));
    }

    // A send whose key and bus_id disagree is rejected too.
    let mut mismatched = second.clone();
    mismatched.inputs[0]
        .sends
        .insert(BusId(1), send(4, 0.0, SendTap::PostFader));
    assert_eq!(
        mismatched.validate(),
        Err(MixerError::UnknownBusReference {
            input_id: InputId(0),
            bus_id: BusId(4),
        })
    );
}

/// Serializes a snapshot that is invalid on purpose, by serializing a valid
/// copy and editing the text would be fragile; instead reuse serde directly.
fn toml_without_validation(snapshot: &MixerSnapshot) -> String {
    toml::to_string(snapshot).expect("toml")
}

#[test]
fn adr0003_a1_a2_a3_a4_a5_full_mixer_routing_and_solo_monitor() {
    let frames = 512;
    let last = frames - 1;
    let values: Vec<f32> = (0..10).map(|i| 0.05 + i as f32 * 0.03).collect();
    let blocks: Vec<Vec<StereoFrame>> = values
        .iter()
        .map(|&v| constant([v, v * 0.5], frames))
        .collect();

    // A1: ten inputs and ten buses with every channel feature active.
    let mut snapshot = MixerSnapshot::new("show");
    snapshot.monitor_device = Some("Monitor".to_string());
    snapshot.buses = (0..10)
        .map(|b| OutputBusConfig::new(BusId(b), format!("bus{b}")))
        .collect();
    snapshot.buses[9].monitor = true;
    snapshot.groups = vec![
        DcaGroupConfig {
            collapsed: true,
            master_gain_db: -6.0,
            ..DcaGroupConfig::new(GroupId(0), "mics")
        },
        DcaGroupConfig::new(GroupId(1), "music"),
        DcaGroupConfig::new(GroupId(2), "fx"),
    ];
    snapshot.inputs = (0..10)
        .map(|i| {
            let mut input = input_with_send(i, i, SendTap::PostFader);
            input.gain_db = -(i as f32);
            input.phase_invert = i % 2 == 1;
            input.delay_ms = i as f32 * 0.5;
            input.conversion_bypass = i % 3 == 0;
            input.pan = i as f32 * 20.0 - 90.0;
            input.group_id = Some(GroupId(i % 3));
            input
        })
        .collect();
    snapshot.inputs[4].muted = true;
    snapshot.inputs[5].enabled = false;
    // Every input also feeds bus 9 pre-fader so it is heard on the monitor.
    for input in &mut snapshot.inputs {
        input
            .sends
            .insert(BusId(9), send(9, -20.0, SendTap::PreFader));
    }

    let post_fader = |s: &MixerSnapshot, i: usize| -> StereoFrame {
        let input = &s.inputs[i];
        let group = &s.groups[input.group_id.unwrap().0 as usize];
        if !input.enabled || input.muted || !group.enabled || group.muted {
            return [0.0, 0.0];
        }
        let sign = if input.phase_invert { -1.0 } else { 1.0 };
        let g = db_to_linear(input.gain_db + group.master_gain_db);
        let (l, r) = pan_gains(input.pan);
        let x = blocks[i][last];
        [sign * x[0] * g * l, sign * x[1] * g * r]
    };
    let pre_fader = |s: &MixerSnapshot, i: usize| -> StereoFrame {
        let input = &s.inputs[i];
        let group = &s.groups[input.group_id.unwrap().0 as usize];
        if !input.enabled || !group.enabled {
            return [0.0, 0.0];
        }
        let sign = if input.phase_invert { -1.0 } else { 1.0 };
        let x = blocks[i][last];
        [sign * x[0], sign * x[1]]
    };
    let render = |s: &MixerSnapshot| {
        let mut engine = engine_with(s);
        assert_eq!(run(&mut engine, &blocks, frames), frames);
        let buses: Vec<Vec<StereoFrame>> = (0..10).map(|b| bus(&engine, b)).collect();
        (buses, engine.monitor_output().to_vec())
    };

    let (buses, monitor) = render(&snapshot);
    for (i, bus_frames) in buses.iter().enumerate().take(9) {
        assert!(all_finite(bus_frames));
        assert_frame(bus_frames[last], post_fader(&snapshot, i));
    }
    assert!(is_silent(&buses[4]), "muted input");
    assert!(is_silent(&buses[5]), "disabled input");
    // Delay: input 8 (4 ms = 192 samples) is still silent before its delay.
    assert_frame(buses[8][191], [0.0, 0.0]);
    assert!(buses[8][192][0] != 0.0);

    // A2: without solo the monitor carries the monitored bus 9.
    for n in 0..frames {
        assert_frame(monitor[n], buses[9][n]);
    }
    let mut pfl = snapshot.clone();
    pfl.inputs[2].solo = SoloMode::Pfl;
    let (pfl_buses, pfl_monitor) = render(&pfl);
    assert_frame(pfl_monitor[last], pre_fader(&pfl, 2));
    let mut afl = snapshot.clone();
    afl.inputs[3].solo = SoloMode::Afl;
    let (afl_buses, afl_monitor) = render(&afl);
    assert_frame(afl_monitor[last], post_fader(&afl, 3));
    let mut both = pfl.clone();
    both.inputs[3].solo = SoloMode::Afl;
    let (_, both_monitor) = render(&both);
    let p = pre_fader(&both, 2);
    let a = post_fader(&both, 3);
    assert_frame(both_monitor[last], [p[0] + a[0], p[1] + a[1]]);
    // Program buses are unchanged by solo.
    for b in 0..10 {
        for n in 0..frames {
            assert_frame(pfl_buses[b][n], buses[b][n]);
            assert_frame(afl_buses[b][n], buses[b][n]);
        }
    }

    // A3: the DCA group keeps `collapsed` and controls its members at once.
    let mut group_solo = snapshot.clone();
    group_solo.groups[0].solo = true;
    let (_, monitor) = render(&group_solo);
    let expected = [0usize, 3, 6, 9]
        .iter()
        .map(|&i| post_fader(&group_solo, i))
        .fold([0.0, 0.0], |acc, f| [acc[0] + f[0], acc[1] + f[1]]);
    assert_frame(monitor[last], expected);
    assert!(group_solo.groups[0].collapsed);

    let mut group_gain = snapshot.clone();
    group_gain.groups[0].master_gain_db = 0.0;
    let (gain_buses, _) = render(&group_gain);
    for i in [0usize, 3, 6] {
        assert_frame(gain_buses[i][last], post_fader(&group_gain, i));
        assert_eq!(group_gain.inputs[i].gain_db, snapshot.inputs[i].gain_db);
    }
    for (label, change) in [
        (
            "muted",
            (|s: &mut MixerSnapshot| s.groups[0].muted = true) as fn(&mut _),
        ),
        ("disabled", |s: &mut MixerSnapshot| {
            s.groups[0].enabled = false
        }),
    ] {
        let mut changed = snapshot.clone();
        change(&mut changed);
        let (changed_buses, _) = render(&changed);
        for i in [0usize, 3, 6] {
            assert!(is_silent(&changed_buses[i]), "group {label}: input {i}");
        }
        assert_frame(changed_buses[1][last], buses[1][last]);
    }

    // A4: send level, tap, bus master gain, and bus mute.
    let mut sends = snapshot.clone();
    sends.inputs[1]
        .sends
        .insert(BusId(1), send(1, -6.0, SendTap::PostFader));
    sends.inputs[2]
        .sends
        .insert(BusId(2), send(2, 0.0, SendTap::PreFader));
    sends.buses[3].master_gain_db = -6.0;
    sends.buses[6].muted = true;
    let (send_buses, _) = render(&sends);
    let post1 = post_fader(&sends, 1);
    let s = db_to_linear(-6.0);
    assert_frame(send_buses[1][last], [post1[0] * s, post1[1] * s]);
    assert_frame(send_buses[2][last], pre_fader(&sends, 2));
    let post3 = post_fader(&sends, 3);
    assert_frame(send_buses[3][last], [post3[0] * s, post3[1] * s]);
    assert!(is_silent(&send_buses[6]));

    // A5: the whole state survives plain text and applies as is.
    let text = sends.to_plaintext().unwrap();
    let restored = MixerSnapshot::from_plaintext(&text).unwrap();
    assert_eq!(restored, sends);
    let mut engine = engine_with(&restored);
    run(&mut engine, &blocks, frames);
    for b in 0..10 {
        assert_eq!(bus(&engine, b), send_buses[b as usize]);
    }
    assert_eq!(engine.snapshot(), &sends);
}
