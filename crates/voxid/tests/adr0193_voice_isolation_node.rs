//! Integration tests for root ADR 0193 (VoiceIsolation neural NS + PB-FDAF AEC node).

use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::time::Instant;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GraphValidationError, InputDevice, NodeGroupConfig, NodePosition, OutputDevice,
    VoiceIsolationPreset, VoxidConfig,
};
#[cfg(feature = "ipc")]
use voxid::engine::ipc_wire::{
    LiveCommitPayload, decode_live_commit_payload, encode_live_commit_payload,
};
use voxid::engine::{
    CompiledAudioGraph, EngineCommand, EngineReconciler, GraphNodeParamKey, ReconcilePlan,
    VOICE_ISOLATION_FRAME_SAMPLES, VoiceIsolationProcessor,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const SAMPLE_RATE: u32 = 48_000;

fn make_node(id: &str, kind: GraphNodeKind, device_id: Option<&str>) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params: BTreeMap::new(),
    }
}

fn make_edge(from_id: &str, to_id: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_id.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to_id.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

fn build_vi_config(
    params: BTreeMap<String, toml::Value>,
    with_ref: bool,
    sample_rate: u32,
    buffer_frames: u32,
) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = sample_rate;
    cfg.audio.buffer_frames = buffer_frames;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    if with_ref {
        cfg.inputs.push(InputDevice::new("sys", "System Audio"));
    }
    cfg.outputs.push(OutputDevice::new("out", "Stream"));

    let mut vi = make_node("n-vi", GraphNodeKind::VoiceIsolation, None);
    vi.params = params;

    let mut nodes = vec![make_node("n-mic", GraphNodeKind::Input, Some("mic"))];
    if with_ref {
        nodes.push(make_node("n-ref", GraphNodeKind::Input, Some("sys")));
    }
    nodes.push(vi);
    nodes.push(make_node("n-out", GraphNodeKind::Output, Some("out")));

    let mut edges = vec![
        make_edge("n-mic", "n-vi", "in"),
        make_edge("n-vi", "n-out", "in"),
    ];
    if with_ref {
        edges.push(make_edge("n-ref", "n-vi", "ref_in"));
    }

    cfg.graph = Some(AudioGraphConfig {
        nodes,
        edges,
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn rms(samples: &[StereoFrame]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|f| 0.5 * (f64::from(f[0]) * f64::from(f[0]) + f64::from(f[1]) * f64::from(f[1])))
        .sum();
    (sum / samples.len() as f64).sqrt() as f32
}

struct XorShift64(u64);

impl XorShift64 {
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        ((x >> 40) as f32) * (2.0 / 16_777_216.0) - 1.0
    }
}

/// Generates harmonic speech-like signal (fundamental 150 Hz + formants/harmonics).
fn synth_speech_sample(n: usize, sr: f32) -> f32 {
    let t = n as f32 / sr;
    // Gentle syllable amplitude modulation (~4 Hz) so it resembles voiced speech.
    let env = 0.75 + 0.25 * (TAU * 3.5 * t).sin();
    let f0 = 150.0 + 18.0 * (TAU * 1.2 * t).sin();
    let mut s = 0.0f32;
    for h in 1..=10 {
        let freq = f0 * h as f32;
        let amp = match h {
            1 => 0.45,
            2 => 0.35,
            3 => 0.25,
            4 => 0.18,
            5 => 0.14,
            6 => 0.10,
            _ => 0.06,
        };
        s += amp * (TAU * freq * t).sin();
    }
    (s * 0.22 * env).clamp(-0.9, 0.9)
}

#[test]
fn adr0193_i1_i2_a1_a2_voice_isolation_zero_alloc_and_buffer_sizes() {
    // A1: Kind metadata, ports, and TOML round-trip.
    assert_eq!(
        GraphNodeKind::VoiceIsolation.display_name(),
        "Voice Isolation"
    );
    assert_eq!(
        GraphNodeKind::VoiceIsolation.ports(),
        (&["in", "ref_in"][..], &["out"][..])
    );
    assert!(GraphNodeKind::intermediate_kinds().contains(&GraphNodeKind::VoiceIsolation));

    // Existing NoiseSuppressor remains unchanged and 0-latency.
    assert_eq!(
        GraphNodeKind::NoiseSuppressor.ports(),
        (&["in"][..], &["out"][..])
    );
    let mut ns_cfg = VoxidConfig::default();
    ns_cfg.audio.sample_rate = SAMPLE_RATE;
    ns_cfg.inputs.push(InputDevice::new("mic", "Mic"));
    ns_cfg.outputs.push(OutputDevice::new("out", "Stream"));
    ns_cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("mic")),
            make_node("n-ns", GraphNodeKind::NoiseSuppressor, None),
            make_node("n-out", GraphNodeKind::Output, Some("out")),
        ],
        edges: vec![
            make_edge("n-in", "n-ns", "in"),
            make_edge("n-ns", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    });
    let ns_graph = CompiledAudioGraph::compile(&ns_cfg, 128).unwrap();
    assert_eq!(ns_graph.latency_frames(), 0);

    // TOML round-trip.
    let params = VoiceIsolationPreset::Standard.to_params_map(0.0);
    let cfg = build_vi_config(params, true, SAMPLE_RATE, 256);
    let toml_text = toml::to_string(&cfg).expect("serialize VoiceIsolation config");
    let decoded: VoxidConfig =
        toml::from_str(&toml_text).expect("deserialize VoiceIsolation config");
    let decoded_vi = decoded
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.id == "n-vi")
        .expect("n-vi node present after TOML round-trip");
    assert_eq!(decoded_vi.kind, GraphNodeKind::VoiceIsolation);

    // A2 + I1 + I2: Zero allocations/deallocations across 64, 128, 256, 512, and NaN/Inf inputs.
    VoiceIsolationProcessor::warmup_thread_local();
    for block_size in [64usize, 128, 256, 512] {
        let cfg = build_vi_config(
            VoiceIsolationPreset::Standard.to_params_map(0.0),
            true,
            SAMPLE_RATE,
            block_size as u32,
        );
        let mut graph = CompiledAudioGraph::compile(&cfg, block_size).unwrap();
        let vi_idx = graph.node_index("n-vi").unwrap();
        assert_eq!(graph.latency_frames(), VOICE_ISOLATION_FRAME_SAMPLES as u32);

        let before_ptrs = graph.work_buffer_capacities_and_ptrs();
        let mut mic = vec![[0.0f32, 0.0f32]; block_size];
        let mut ref_buf = vec![[0.0f32, 0.0f32]; block_size];
        let mut out = vec![[0.0f32, 0.0f32]; block_size];

        // Fill non-trivial audio + inject NaN/Inf on later block.
        for i in 0..block_size {
            let s = synth_speech_sample(i, SAMPLE_RATE as f32);
            mic[i] = [s, s * 0.8];
            ref_buf[i] = [0.1 * (TAU * 220.0 * i as f32 / SAMPLE_RATE as f32).sin(); 2];
        }

        // Empty block (n = 0) must be safe.
        assert_eq!(
            graph.process_block(&[&mic[..], &ref_buf[..]], &mut [&mut out[..]], 0),
            0
        );

        reset_thread_counters();
        set_thread_counting(true);
        for b in 0..16 {
            if b == 8 {
                mic[0] = [f32::NAN, f32::INFINITY];
                ref_buf[block_size / 2] = [f32::NEG_INFINITY, f32::NAN];
            } else {
                for (i, slot) in mic.iter_mut().enumerate().take(block_size) {
                    let s = synth_speech_sample(b * block_size + i, SAMPLE_RATE as f32);
                    *slot = [s, s * 0.9];
                }
            }
            let written =
                graph.process_block(&[&mic[..], &ref_buf[..]], &mut [&mut out[..]], block_size);
            assert_eq!(written, block_size);
            for frame in &out {
                assert!(
                    frame[0].is_finite() && frame[1].is_finite(),
                    "non-finite output at block_size={block_size}, b={b}: {frame:?}"
                );
            }
            let vi = graph.voice_isolation_processor(vi_idx).unwrap();
            let (in_len, out_len) = vi.fifo_lengths();
            assert_eq!(
                in_len + out_len,
                VOICE_ISOLATION_FRAME_SAMPLES,
                "FIFO invariant violated at block_size={block_size}, b={b}: in={in_len} out={out_len}"
            );
        }
        set_thread_counting(false);

        assert_eq!(
            thread_alloc_count(),
            0,
            "unexpected heap allocs at block_size={block_size}"
        );
        assert_eq!(
            thread_dealloc_count(),
            0,
            "unexpected heap deallocs at block_size={block_size}"
        );
        assert_eq!(graph.work_buffer_capacities_and_ptrs(), before_ptrs);

        // Bypass and disabled report 0 latency.
        graph.set_node_bypass(vi_idx, true);
        assert_eq!(graph.latency_frames(), 0);
        graph.set_node_bypass(vi_idx, false);
        assert_eq!(graph.latency_frames(), VOICE_ISOLATION_FRAME_SAMPLES as u32);
        graph.set_node_enabled(vi_idx, false);
        assert_eq!(graph.latency_frames(), 0);
    }

    // Non-48 kHz sample rates must run finite and zero-alloc after warmup (including low rates).
    for sr in [8_000u32, 16_000, 44_100, 96_000] {
        let cfg = build_vi_config(
            VoiceIsolationPreset::Standard.to_params_map(0.0),
            false,
            sr,
            512,
        );
        let mut graph = CompiledAudioGraph::compile(&cfg, 512).unwrap();
        let expected_lat = ((480.0 * sr as f64) / 48_000.0).round() as u32;
        assert_eq!(graph.latency_frames(), expected_lat);
        let mic = vec![[0.1f32, -0.1f32]; 512];
        let mut out = vec![[0.0f32, 0.0f32]; 512];
        reset_thread_counters();
        set_thread_counting(true);
        for _ in 0..4 {
            graph.process_block(&[&mic[..]], &mut [&mut out[..]], 512);
            for frame in &out {
                assert!(frame[0].is_finite() && frame[1].is_finite());
            }
        }
        set_thread_counting(false);
        assert_eq!(thread_alloc_count(), 0, "unexpected alloc at sr={sr}");
        assert_eq!(thread_dealloc_count(), 0, "unexpected dealloc at sr={sr}");
    }
}

#[test]
fn adr0193_i3_i5_a3_voice_isolation_ns_snr_and_voice_clarity() {
    let params = VoiceIsolationPreset::Standard.to_params_map(0.0);
    let mut vi = VoiceIsolationProcessor::from_params(&params, SAMPLE_RATE);

    let mut rng = XorShift64(0xDEAD_BEEF_CAFE_BABE);
    let block = 480usize;

    // 1. Alternating harmonic speech (150 Hz series) and stationary white noise at SNR = 0 dB
    //    (matches ADR 0193 test design directly).
    let speech_ref: Vec<StereoFrame> = (0..block * 100)
        .map(|i| {
            let v = synth_speech_sample(i, SAMPLE_RATE as f32);
            [v, v]
        })
        .collect();
    let target_speech_rms = rms(&speech_ref[block * 20..]);
    // Uniform [-1, 1] has RMS = 1/sqrt(3) ≈ 0.577.
    let noise_amp = target_speech_rms * 3.0_f32.sqrt();

    let alt_blocks = 200usize;
    let mut alt_in = vec![[0.0f32; 2]; block * alt_blocks];
    let mut alt_out = vec![[0.0f32; 2]; block * alt_blocks];
    for b in 0..alt_blocks {
        let is_speech = (50..100).contains(&b) || (150..200).contains(&b);
        for i in 0..block {
            let idx = b * block + i;
            let n = rng.next_f32() * noise_amp;
            let s = if is_speech {
                synth_speech_sample(idx, SAMPLE_RATE as f32)
            } else {
                0.0
            };
            alt_in[idx] = [s + n, s + n];
        }
    }
    for i in (0..alt_in.len()).step_by(block) {
        vi.process_block(
            &alt_in[i..i + block],
            None,
            &mut alt_out[i..i + block],
            true,
            false,
        );
    }
    let gap_in_rms = rms(&alt_in[block * 120..block * 145]);
    let gap_out_rms = rms(&alt_out[block * 120..block * 145]);
    let gap_atten_db = 20.0 * (gap_in_rms / gap_out_rms.max(1e-7)).log10();

    // 2. Measure clean speech preservation (after fresh reset).
    vi.reset_dsp_state();
    let mut speech_out = vec![[0.0f32; 2]; speech_ref.len()];
    for i in (0..speech_ref.len()).step_by(block) {
        vi.process_block(
            &speech_ref[i..i + block],
            None,
            &mut speech_out[i..i + block],
            true,
            false,
        );
    }
    let in_speech_rms = rms(&speech_ref[block * 30..block * 90]);
    let out_speech_rms = rms(&speech_out[block * 30..block * 90]);
    let speech_keep_ratio = out_speech_rms / in_speech_rms.max(1e-7);

    eprintln!(
        "ADR0193 A3 NS metrics (SNR=0dB): gap_atten_db={gap_atten_db:.2} dB, \
         speech_keep_ratio={speech_keep_ratio:.3}"
    );
    assert!(
        gap_atten_db >= 10.0,
        "expected >= 10 dB noise-gap attenuation during alternating speech, got {gap_atten_db:.2} dB"
    );
    assert!(
        speech_keep_ratio >= 0.85,
        "expected >= 0.85 speech RMS preservation, got {speech_keep_ratio:.3}"
    );
}

#[test]
fn adr0193_i3_i6_a4_voice_isolation_aec_erle_and_double_talk() {
    let block = 480usize;
    let total_blocks = 200usize; // 2.0 s @ 48 kHz
    let total_len = block * total_blocks;

    // Generate far-end pink-ish noise + speech modulation.
    let mut rng = XorShift64(0x1234_5678_9ABC_DEF0);
    let mut b0 = 0.0f32;
    let mut b1 = 0.0f32;
    let mut b2 = 0.0f32;
    let mut far_end = vec![0.0f32; total_len];
    for (i, sample) in far_end.iter_mut().enumerate() {
        let w = rng.next_f32() * 0.25;
        b0 = 0.997 * b0 + w * 0.029;
        b1 = 0.985 * b1 + w * 0.032;
        b2 = 0.950 * b2 + w * 0.048;
        let pink = b0 + b1 + b2 + w * 0.08;
        let tone = synth_speech_sample(i, SAMPLE_RATE as f32) * 0.4;
        *sample = (pink + tone).clamp(-0.7, 0.7);
    }

    // Simulated room echo path: 25 ms delay (1200 samples) + decaying FIR reverb tail (ERL ~ 0 dB).
    let delay = 1200usize;
    let fir_taps = [0.72f32, 0.35, -0.22, 0.14, 0.09, -0.06, 0.04, 0.025];
    let fir_spacing = 48usize;
    let mut echo = vec![0.0f32; total_len];
    for i in 0..total_len {
        let mut acc = 0.0f32;
        for (ti, &tap) in fir_taps.iter().enumerate() {
            let d = delay + ti * fir_spacing;
            if i >= d {
                acc += far_end[i - d] * tap;
            }
        }
        echo[i] = acc;
    }

    // 1. Single-talk far-end convergence (ERLE >= 15 dB in last 0.5 s).
    let mut params = VoiceIsolationPreset::Standard.to_params_map(0.0);
    // Test AEC + RES convergence independently of NS (and check full Standard too).
    params.insert("ns_enabled".to_string(), toml::Value::Boolean(false));
    params.insert(
        "voice_gate_threshold_db".to_string(),
        toml::Value::Float(-90.0),
    );
    let mut vi = VoiceIsolationProcessor::from_params(&params, SAMPLE_RATE);

    let mic_st: Vec<StereoFrame> = echo.iter().map(|&e| [e, e]).collect();
    let ref_st: Vec<StereoFrame> = far_end.iter().map(|&r| [r, r]).collect();
    let mut out_st = vec![[0.0f32; 2]; total_len];

    for i in (0..total_len).step_by(block) {
        vi.process_block(
            &mic_st[i..i + block],
            Some(&ref_st[i..i + block]),
            &mut out_st[i..i + block],
            true,
            false,
        );
    }

    let tail_start = block * 150; // last 0.5 s (1.5 s .. 2.0 s)
    let echo_rms = rms(&mic_st[tail_start..]);
    let residual_rms = rms(&out_st[tail_start..]);
    let erle_db = 20.0 * (echo_rms / residual_rms.max(1e-7)).log10();
    eprintln!("ADR0193 A4 AEC single-talk ERLE (last 0.5s): {erle_db:.2} dB");
    assert!(
        erle_db >= 15.0,
        "expected >= 15.0 dB ERLE after 1.5 s, got {erle_db:.2} dB"
    );

    // 2. Double-talk preservation: inject near-end speech during 1.5 s .. 2.0 s.
    let mut vi_dt = VoiceIsolationProcessor::from_params(&params, SAMPLE_RATE);
    let mut mic_dt = mic_st.clone();
    let mut near_end = vec![[0.0f32; 2]; total_len];
    let dt_start = block * 150;
    for i in dt_start..total_len {
        let s = synth_speech_sample(i, SAMPLE_RATE as f32);
        near_end[i] = [s, s];
        mic_dt[i] = [mic_dt[i][0] + s, mic_dt[i][1] + s];
    }
    let mut out_dt = vec![[0.0f32; 2]; total_len];
    for i in (0..total_len).step_by(block) {
        vi_dt.process_block(
            &mic_dt[i..i + block],
            Some(&ref_st[i..i + block]),
            &mut out_dt[i..i + block],
            true,
            false,
        );
    }
    // Account for 480-sample latency when comparing output RMS against near-end speech RMS.
    let near_rms = rms(&near_end[dt_start..total_len - 480]);
    let dt_out_rms = rms(&out_dt[dt_start + 480..total_len]);
    let dt_keep = dt_out_rms / near_rms.max(1e-7);
    eprintln!("ADR0193 A4 double-talk near-end RMS ratio: {dt_keep:.3}");
    assert!(
        dt_keep >= 0.80,
        "expected >= 0.80 double-talk near-end RMS preservation, got {dt_keep:.3}"
    );

    // 3. I3: `ref_in` must NOT leak into `out` when `mic_in` is silent.
    let cfg = build_vi_config(
        VoiceIsolationPreset::Standard.to_params_map(0.0),
        true,
        SAMPLE_RATE,
        512,
    );
    let mut graph = CompiledAudioGraph::compile(&cfg, 512).unwrap();
    let zero_mic = vec![[0.0f32; 2]; 512];
    let loud_ref = vec![[0.5f32, -0.5f32]; 512];
    let mut out = vec![[0.0f32; 2]; 512];
    for _ in 0..8 {
        graph.process_block(&[&zero_mic[..], &loud_ref[..]], &mut [&mut out[..]], 512);
        for frame in &out {
            assert!(
                frame[0].abs() < 1e-6 && frame[1].abs() < 1e-6,
                "ref_in leaked into output: {frame:?}"
            );
        }
    }
}

#[test]
fn adr0193_i4_a1_a5_reconciler_ipc_wire_and_param_clamping() {
    // 1. TOML validation: booleans / strict integers 0|1 / preset strings / strict integers 0..=3.
    let mut ok_params = BTreeMap::new();
    ok_params.insert(
        "preset".to_string(),
        toml::Value::String("light".to_string()),
    );
    ok_params.insert("ns_enabled".to_string(), toml::Value::Boolean(true));
    ok_params.insert("aec_enabled".to_string(), toml::Value::Integer(0));
    ok_params.insert("ns_strength".to_string(), toml::Value::Float(0.5));
    ok_params.insert("aec_strength".to_string(), toml::Value::Integer(1));
    ok_params.insert("aec_delay_ms".to_string(), toml::Value::Float(25.0));
    ok_params.insert(
        "residual_echo_suppression".to_string(),
        toml::Value::Float(0.5),
    );
    ok_params.insert(
        "voice_gate_threshold_db".to_string(),
        toml::Value::Float(-55.0),
    );
    let ok_cfg = build_vi_config(ok_params, false, SAMPLE_RATE, 256);
    assert!(ok_cfg.validate().is_ok());

    let mut int_preset = VoiceIsolationPreset::Standard.to_params_map(0.0);
    int_preset.insert("preset".to_string(), toml::Value::Integer(3));
    assert!(
        build_vi_config(int_preset, false, SAMPLE_RATE, 256)
            .validate()
            .is_ok()
    );

    // Reject float/invalid bool, float/out-of-range preset, unknown string, out-of-range continuous.
    let bad_cases: Vec<(&str, toml::Value)> = vec![
        ("ns_enabled", toml::Value::Float(1.0)),
        ("ns_enabled", toml::Value::Integer(2)),
        ("aec_enabled", toml::Value::String("true".to_string())),
        ("preset", toml::Value::Float(2.0)),
        ("preset", toml::Value::Integer(4)),
        ("preset", toml::Value::String("ultra".to_string())),
        ("ns_strength", toml::Value::Float(1.5)),
        ("aec_delay_ms", toml::Value::Float(250.0)),
        ("voice_gate_threshold_db", toml::Value::Float(-10.0)),
    ];
    for (key, val) in bad_cases {
        let mut p = VoiceIsolationPreset::Standard.to_params_map(0.0);
        p.insert(key.to_string(), val.clone());
        let cfg = build_vi_config(p, false, SAMPLE_RATE, 256);
        assert!(
            cfg.validate().is_err(),
            "expected validation error for {key}={val:?}"
        );
    }

    // 2. NodeGroup inclusion MUST be rejected with IncompatibleGroupNodeArity.
    let mut grouped = build_vi_config(
        VoiceIsolationPreset::Standard.to_params_map(0.0),
        false,
        SAMPLE_RATE,
        256,
    );
    grouped
        .graph
        .as_mut()
        .unwrap()
        .node_groups
        .push(NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Invalid Group".to_string(),
            node_ids: vec!["n-vi".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 0.0, y: 0.0 },
        });
    let err = grouped
        .graph
        .as_ref()
        .unwrap()
        .validate_and_sort(&grouped.inputs, &grouped.outputs)
        .unwrap_err();
    assert!(
        matches!(
            err,
            GraphValidationError::IncompatibleGroupNodeArity {
                kind: GraphNodeKind::VoiceIsolation,
                ..
            }
        ),
        "expected IncompatibleGroupNodeArity, got {err:?}"
    );

    // 3. `set_param` clamping & preset-only update contract (does not overwrite other 7 params).
    let mut vi = VoiceIsolationProcessor::from_params(
        &VoiceIsolationPreset::Standard.to_params_map(0.0),
        SAMPLE_RATE,
    );
    vi.set_param(GraphNodeParamKey::NsStrength, -5.0);
    vi.set_param(GraphNodeParamKey::AecStrength, 9.0);
    vi.set_param(GraphNodeParamKey::AecDelayMs, 999.0);
    vi.set_param(GraphNodeParamKey::ResidualEchoSuppression, -0.5);
    vi.set_param(GraphNodeParamKey::VoiceGateThresholdDb, 0.0);
    vi.set_param(GraphNodeParamKey::NsEnabled, 0.4);
    vi.set_param(GraphNodeParamKey::AecEnabled, 0.6);
    vi.set_param(GraphNodeParamKey::VoiceIsolationPreset, 0.0); // Off identifier only!
    let (ns_en, ns_s, aec_en, aec_s, delay, res, gate) = vi.current_params();
    assert!(!ns_en);
    assert_eq!(ns_s, 0.0);
    assert!(aec_en);
    assert_eq!(aec_s, 1.0);
    assert_eq!(delay, 200.0);
    assert_eq!(res, 0.0);
    assert_eq!(gate, -20.0);
    assert_eq!(vi.preset(), VoiceIsolationPreset::Off);

    // NaN/Inf ignored.
    vi.set_param(GraphNodeParamKey::NsStrength, f32::NAN);
    assert_eq!(vi.current_params().1, 0.0);

    // 4. Bypass/disable settle clears state (I4).
    let mut vi_rst = VoiceIsolationProcessor::from_params(
        &VoiceIsolationPreset::Standard.to_params_map(0.0),
        SAMPLE_RATE,
    );
    let loud = vec![[0.6f32, 0.6f32]; 480];
    let mut out = vec![[0.0f32; 2]; 480];
    vi_rst.process_block(&loud, Some(&loud), &mut out, true, false);
    // Disable and process long enough for ramp to settle.
    for _ in 0..8 {
        vi_rst.process_block(&loud, Some(&loud), &mut out, false, false);
    }
    assert!(out.iter().all(|f| f[0].abs() < 1e-6 && f[1].abs() < 1e-6));
    assert_eq!(vi_rst.fifo_lengths(), (0, VOICE_ISOLATION_FRAME_SAMPLES));

    // 5. IPC wire tags 33..=40 round-trip.
    let commands = vec![
        EngineCommand::SetGraphNodeParam {
            node_index: 1,
            key: GraphNodeParamKey::VoiceIsolationPreset,
            value: 3.0,
        },
        EngineCommand::SetGraphNodeParam {
            node_index: 1,
            key: GraphNodeParamKey::NsEnabled,
            value: 1.0,
        },
        EngineCommand::SetGraphNodeParam {
            node_index: 1,
            key: GraphNodeParamKey::NsStrength,
            value: 0.75,
        },
        EngineCommand::SetGraphNodeParam {
            node_index: 1,
            key: GraphNodeParamKey::AecEnabled,
            value: 1.0,
        },
        EngineCommand::SetGraphNodeParam {
            node_index: 1,
            key: GraphNodeParamKey::AecStrength,
            value: 0.65,
        },
        EngineCommand::SetGraphNodeParam {
            node_index: 1,
            key: GraphNodeParamKey::AecDelayMs,
            value: 25.0,
        },
        EngineCommand::SetGraphNodeParam {
            node_index: 1,
            key: GraphNodeParamKey::ResidualEchoSuppression,
            value: 0.7,
        },
        EngineCommand::SetGraphNodeParam {
            node_index: 1,
            key: GraphNodeParamKey::VoiceGateThresholdDb,
            value: -60.0,
        },
    ];
    #[cfg(feature = "ipc")]
    {
        let payload = LiveCommitPayload {
            expected_revision: 7,
            commands: commands.clone(),
            output_driver_toggles: Vec::new(),
            input_driver_toggles: Vec::new(),
        };
        let encoded = encode_live_commit_payload(&payload).expect("encode tags 33..=40");
        let decoded = decode_live_commit_payload(&encoded).expect("decode tags 33..=40");
        assert_eq!(decoded.commands, commands);
    }
    #[cfg(not(feature = "ipc"))]
    let _ = &commands;

    // 6. Reconciler diffs all 8 params as LiveCommands without rebuilding graph.
    let committed = build_vi_config(
        VoiceIsolationPreset::Standard.to_params_map(0.0),
        true,
        SAMPLE_RATE,
        256,
    );
    let mut desired = committed.clone();
    let desired_vi = desired
        .graph
        .as_mut()
        .unwrap()
        .nodes
        .iter_mut()
        .find(|n| n.id == "n-vi")
        .unwrap();
    desired_vi.params = VoiceIsolationPreset::Aggressive.to_params_map(30.0);
    desired_vi
        .params
        .insert("ns_enabled".to_string(), toml::Value::Boolean(false));

    let plan = EngineReconciler::diff(&committed, &desired).expect("reconcile diff");
    match plan {
        ReconcilePlan::LiveCommands { commands, .. } => {
            assert!(
                commands.iter().any(|c| matches!(
                    c,
                    EngineCommand::SetGraphNodeParam {
                        key: GraphNodeParamKey::VoiceIsolationPreset,
                        ..
                    }
                )),
                "missing preset command: {commands:?}"
            );
            assert!(
                commands
                    .iter()
                    .any(|c| matches!(c, EngineCommand::SetGraphNodeParam { key: GraphNodeParamKey::NsEnabled, value, .. } if *value == 0.0)),
                "missing ns_enabled command: {commands:?}"
            );
            // Aggressive vs Standard differs on 7 of 8 keys (plus ns_enabled toggled false -> still 7 because aec_enabled stays true).
            assert_eq!(commands.len(), 7);
        }
        other => panic!("expected LiveCommands without graph swap, got {other:?}"),
    }
}

#[test]
fn adr0193_a5_voice_isolation_cpu_budget_bench() {
    let mut vi = VoiceIsolationProcessor::from_params(
        &VoiceIsolationPreset::Standard.to_params_map(0.0),
        SAMPLE_RATE,
    );
    let frames = VOICE_ISOLATION_FRAME_SAMPLES;
    let iters = 200usize; // 2.0 s

    // Mono fast-path (L == R)
    let mono_mic: Vec<StereoFrame> = (0..frames)
        .map(|i| {
            let s = synth_speech_sample(i, SAMPLE_RATE as f32);
            [s, s]
        })
        .collect();
    let ref_sig: Vec<StereoFrame> = (0..frames)
        .map(|i| {
            let r = 0.2 * (TAU * 330.0 * i as f32 / SAMPLE_RATE as f32).sin();
            [r, r]
        })
        .collect();
    let mut out = vec![[0.0f32; 2]; frames];

    let start_mono = Instant::now();
    for _ in 0..iters {
        vi.process_block(&mono_mic, Some(&ref_sig), &mut out, true, false);
    }
    let avg_mono_ms = start_mono.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Stereo (L != R)
    let stereo_mic: Vec<StereoFrame> = (0..frames)
        .map(|i| {
            let s = synth_speech_sample(i, SAMPLE_RATE as f32);
            [s, -s * 0.9]
        })
        .collect();
    let start_stereo = Instant::now();
    for _ in 0..iters {
        vi.process_block(&stereo_mic, Some(&ref_sig), &mut out, true, false);
    }
    let avg_stereo_ms = start_stereo.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    eprintln!(
        "ADR0193 A5 CPU bench (debug_assertions={}): mono={avg_mono_ms:.3} ms/frame, stereo={avg_stereo_ms:.3} ms/frame",
        cfg!(debug_assertions)
    );
    // ADR 0193 A5 specifies <= 1.5 ms/frame in release builds.
    if !cfg!(debug_assertions) {
        assert!(
            avg_mono_ms <= 1.5,
            "mono avg {avg_mono_ms:.3} ms exceeded 1.5 ms RT budget"
        );
        assert!(
            avg_stereo_ms <= 1.5,
            "stereo avg {avg_stereo_ms:.3} ms exceeded 1.5 ms RT budget"
        );
    }
}
