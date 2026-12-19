//! Integration tests for ADR 0163 (zero-allocation stereo reverb DSP node).

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GraphValidationError, InputDevice, NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::reverb::{MAX_REVERB_PRE_DELAY_SAMPLES, ReverbProcessor};
use voxid::engine::{
    CompiledAudioGraph, EngineCommand, EngineReconciler, GraphNodeParamKey, ReconcilePlan,
};
use voxid::mixer::StereoFrame;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

const SAMPLE_RATE: u32 = 48_000;
const BLOCK_FRAMES: usize = 128;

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

fn make_edge(from_id: &str, to_id: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_id.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to_id.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    }
}

fn build_reverb_config(params: BTreeMap<String, toml::Value>) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = SAMPLE_RATE;
    cfg.audio.buffer_frames = BLOCK_FRAMES as u32;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));

    let mut rev = make_node("n-rev", GraphNodeKind::Reverb, None);
    rev.params = params;

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("mic")),
            rev,
            make_node("n-out", GraphNodeKind::Output, Some("stream")),
        ],
        edges: vec![make_edge("n-in", "n-rev"), make_edge("n-rev", "n-out")],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

fn default_reverb_params() -> BTreeMap<String, toml::Value> {
    let mut params = BTreeMap::new();
    params.insert("room_size".to_string(), toml::Value::Float(0.5));
    params.insert("damping".to_string(), toml::Value::Float(0.5));
    params.insert("pre_delay_ms".to_string(), toml::Value::Float(10.0));
    params.insert("low_cut_hz".to_string(), toml::Value::Float(80.0));
    params.insert("stereo_width".to_string(), toml::Value::Float(1.0));
    params.insert("mix_pct".to_string(), toml::Value::Float(25.0));
    params
}

fn rms(frames: &[StereoFrame]) -> f32 {
    if frames.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = frames
        .iter()
        .map(|f| (f[0] as f64) * (f[0] as f64) + (f[1] as f64) * (f[1] as f64))
        .sum();
    (sum_sq / (frames.len() * 2) as f64).sqrt() as f32
}

fn max_abs(frames: &[StereoFrame]) -> f32 {
    frames
        .iter()
        .flat_map(|f| [f[0].abs(), f[1].abs()])
        .fold(0.0_f32, f32::max)
}

#[test]
fn adr0163_i1_nan_inf_and_denormal_inputs_produce_finite_clean_state() {
    let mut params = BTreeMap::new();
    params.insert("room_size".to_string(), toml::Value::Float(f64::NAN));
    params.insert("damping".to_string(), toml::Value::Float(f64::INFINITY));
    params.insert("pre_delay_ms".to_string(), toml::Value::Float(-50.0));
    params.insert(
        "low_cut_hz".to_string(),
        toml::Value::Float(f64::NEG_INFINITY),
    );
    params.insert("stereo_width".to_string(), toml::Value::Float(5.0));
    params.insert("mix_pct".to_string(), toml::Value::Float(100.0));

    let mut rev = ReverbProcessor::from_params(&params, SAMPLE_RATE);
    rev.set_param(GraphNodeParamKey::RoomSize, 2.0);
    rev.set_param(GraphNodeParamKey::Damping, -1.0);
    rev.set_param(GraphNodeParamKey::LowCutHz, f32::NAN);
    rev.set_param(GraphNodeParamKey::StereoWidth, f32::INFINITY);
    rev.set_param(GraphNodeParamKey::PreDelayMs, 999.0);
    rev.set_param(GraphNodeParamKey::MixPct, 100.0);

    // Empty block safety
    let empty_in: [StereoFrame; 0] = [];
    let mut empty_out: [StereoFrame; 0] = [];
    rev.process_block(&empty_in, &mut empty_out, true, false);

    let poison = [
        [f32::NAN, f32::INFINITY],
        [f32::NEG_INFINITY, 1.0e-30],
        [1.0e-25, -1.0e-32],
        [0.0, 0.0],
    ];
    let mut out = [[0.0_f32; 2]; 4];
    rev.process_block(&poison, &mut out, true, false);
    for frame in out {
        assert!(frame[0].is_finite(), "non-finite L output: {frame:?}");
        assert!(frame[1].is_finite(), "non-finite R output: {frame:?}");
    }

    // Denormal-only input must leave zero output after processing silence.
    let silence = [[0.0_f32; 2]; 256];
    let mut tail = [[0.0_f32; 2]; 256];
    for _ in 0..80 {
        rev.process_block(&silence, &mut tail, true, false);
        for frame in tail {
            assert!(frame[0].is_finite() && frame[1].is_finite());
            assert!(
                frame[0] == 0.0 && frame[1] == 0.0,
                "expected clean zero tail from poison/denormal input, got {frame:?}"
            );
        }
    }

    // Also verify high sample rate (96 kHz, 200 ms pre-delay) clamps safely without panic.
    let mut params_96k = default_reverb_params();
    params_96k.insert("pre_delay_ms".to_string(), toml::Value::Float(200.0));
    params_96k.insert("mix_pct".to_string(), toml::Value::Float(100.0));
    let mut rev_96k = ReverbProcessor::from_params(&params_96k, 96_000);
    let mut imp = vec![[0.0_f32; 2]; MAX_REVERB_PRE_DELAY_SAMPLES + 4096];
    imp[0] = [1.0, 1.0];
    let mut out_96k = vec![[0.0_f32; 2]; imp.len()];
    rev_96k.process_block(&imp, &mut out_96k, true, false);
    assert!(
        out_96k.iter().all(|f| f[0].is_finite() && f[1].is_finite()),
        "96 kHz reverb output must stay finite"
    );
    assert!(
        max_abs(&out_96k) > 0.0,
        "96 kHz reverb must produce non-zero wet output"
    );

    // Compiled graph path with NaN / Inf / denormals
    let cfg = build_reverb_config(default_reverb_params());
    let mut graph = CompiledAudioGraph::compile(&cfg, BLOCK_FRAMES).unwrap();
    let rev_idx = graph.node_index("n-rev").unwrap();
    graph.set_node_param(rev_idx, GraphNodeParamKey::RoomSize, 2.0);
    graph.set_node_param(rev_idx, GraphNodeParamKey::LowCutHz, f32::NAN);

    let mut in_buf = vec![[0.0_f32; 2]; BLOCK_FRAMES];
    in_buf[0] = [f32::NAN, f32::INFINITY];
    in_buf[1] = [f32::NEG_INFINITY, 1.0e-30];
    let mut out_buf = vec![[0.0_f32; 2]; BLOCK_FRAMES];
    let inputs: [&[StereoFrame]; 1] = [&in_buf];
    let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
    graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    assert!(out_buf.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
}

#[test]
fn adr0163_i2_impulse_response_decays_stably_including_max_room_size() {
    let total_frames = 96_000;
    let mut input = vec![[0.0_f32; 2]; total_frames + 1];
    input[0] = [1.0, 1.0];

    for (room_size, damping) in [(0.0, 0.5), (0.5, 0.5), (1.0, 0.0)] {
        let mut params = default_reverb_params();
        params.insert("room_size".to_string(), toml::Value::Float(room_size));
        params.insert("damping".to_string(), toml::Value::Float(damping));
        params.insert("pre_delay_ms".to_string(), toml::Value::Float(0.0));
        params.insert("mix_pct".to_string(), toml::Value::Float(100.0));

        let mut rev = ReverbProcessor::from_params(&params, SAMPLE_RATE);
        let mut output = vec![[0.0_f32; 2]; input.len()];
        rev.process_block(&input, &mut output, true, false);

        assert!(
            output.iter().all(|f| f[0].is_finite() && f[1].is_finite()),
            "room_size={room_size}: output must be finite"
        );

        let tail_start = 1 + (total_frames * 9) / 10;
        let tail_rms = rms(&output[tail_start..]);
        let peak_window_rms = output[..total_frames / 2]
            .chunks(512)
            .map(rms)
            .fold(0.0_f32, f32::max);

        assert!(
            peak_window_rms > 0.0,
            "room_size={room_size}: expected non-zero initial reverb response"
        );
        assert!(
            tail_rms < peak_window_rms,
            "room_size={room_size}, damping={damping}: expected decay (tail_rms={tail_rms} < peak_window_rms={peak_window_rms})"
        );
    }

    // Verify exact pre-delay + shortest comb onset at 48 kHz (200 ms = 9600, min comb = 1215 -> 10815).
    let mut params = default_reverb_params();
    params.insert("pre_delay_ms".to_string(), toml::Value::Float(200.0));
    params.insert("mix_pct".to_string(), toml::Value::Float(100.0));
    let mut rev = ReverbProcessor::from_params(&params, SAMPLE_RATE);
    let mut imp = vec![[0.0_f32; 2]; 12_000];
    imp[0] = [1.0, 1.0];
    let mut out = vec![[0.0_f32; 2]; imp.len()];
    rev.process_block(&imp, &mut out, true, false);

    assert!(
        out[..9600].iter().all(|f| f[0] == 0.0 && f[1] == 0.0),
        "first 9600 samples must be strictly silent"
    );
    let first_nonzero = out
        .iter()
        .position(|f| f[0] != 0.0 || f[1] != 0.0)
        .expect("expected non-zero reverb onset");
    assert_eq!(
        first_nonzero, 10_815,
        "expected first non-zero sample at 9600 + 1215 = 10815, got {first_nonzero}"
    );
}

#[test]
fn adr0163_i3_mix_zero_is_exact_passthrough() {
    let mut params = default_reverb_params();
    params.insert("mix_pct".to_string(), toml::Value::Float(0.0));
    let mut rev = ReverbProcessor::from_params(&params, SAMPLE_RATE);

    let mut input = vec![[0.0_f32; 2]; 512];
    for (i, frame) in input.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE as f32;
        frame[0] = (TAU * 440.0 * t).sin() * 0.7;
        frame[1] = (TAU * 660.0 * t).cos() * 0.5;
    }
    input[10] = [f32::NAN, -0.0];
    input[11] = [1.0e-30, -1.0e-30];

    let mut output = vec![[0.0_f32; 2]; input.len()];
    rev.process_block(&input, &mut output, true, false);

    for (i, (inp, out)) in input.iter().zip(output.iter()).enumerate() {
        let expected_l = if inp[0].is_finite() { inp[0] } else { 0.0 };
        let expected_r = if inp[1].is_finite() { inp[1] } else { 0.0 };
        assert_eq!(
            out[0].to_bits(),
            expected_l.to_bits(),
            "frame {i} L mismatch: {} vs {}",
            out[0],
            expected_l
        );
        assert_eq!(
            out[1].to_bits(),
            expected_r.to_bits(),
            "frame {i} R mismatch: {} vs {}",
            out[1],
            expected_r
        );
    }
}

#[test]
fn adr0163_i3_stereo_width_controls_lr_decorrelation() {
    let mut input = vec![[0.0_f32; 2]; 8192];
    input[0] = [1.0, 1.0];

    let mut params_mono = default_reverb_params();
    params_mono.insert("mix_pct".to_string(), toml::Value::Float(100.0));
    params_mono.insert("stereo_width".to_string(), toml::Value::Float(0.0));
    params_mono.insert("pre_delay_ms".to_string(), toml::Value::Float(0.0));
    let mut rev_mono = ReverbProcessor::from_params(&params_mono, SAMPLE_RATE);
    let mut out_mono = vec![[0.0_f32; 2]; input.len()];
    rev_mono.process_block(&input, &mut out_mono, true, false);

    assert!(max_abs(&out_mono) > 0.0);
    for (i, frame) in out_mono.iter().enumerate() {
        assert_eq!(
            frame[0].to_bits(),
            frame[1].to_bits(),
            "width=0.0 frame {i} must have identical L/R, got {frame:?}"
        );
    }

    let mut params_wide = params_mono;
    params_wide.insert("stereo_width".to_string(), toml::Value::Float(1.0));
    let mut rev_wide = ReverbProcessor::from_params(&params_wide, SAMPLE_RATE);
    let mut out_wide = vec![[0.0_f32; 2]; input.len()];
    rev_wide.process_block(&input, &mut out_wide, true, false);

    let diff_energy: f64 = out_wide
        .iter()
        .map(|f| {
            let d = (f[0] - f[1]) as f64;
            d * d
        })
        .sum();
    assert!(
        diff_energy > 0.0,
        "width=1.0 must produce positive L-R difference energy"
    );
}

#[test]
fn adr0163_i4_enable_and_bypass_crossfade_and_reset_clears_reverb_tail() {
    let mut params = default_reverb_params();
    params.insert("room_size".to_string(), toml::Value::Float(0.9));
    params.insert("pre_delay_ms".to_string(), toml::Value::Float(0.0));
    params.insert("mix_pct".to_string(), toml::Value::Float(100.0));

    // Disable path
    let mut rev = ReverbProcessor::from_params(&params, SAMPLE_RATE);
    let mut tone = vec![[0.0_f32; 2]; 4096];
    for (i, frame) in tone.iter_mut().enumerate() {
        let s = (TAU * 440.0 * i as f32 / SAMPLE_RATE as f32).sin() * 0.8;
        *frame = [s, s];
    }
    let mut out = vec![[0.0_f32; 2]; tone.len()];
    rev.process_block(&tone, &mut out, true, false);
    assert!(max_abs(&out[2048..]) > 0.01);

    // Toggle enabled true -> false and verify smooth ramp without step click
    let last_active = out[out.len() - 1];
    let mut fade_out = vec![[0.0_f32; 2]; 1024];
    rev.process_block(&tone[..1024], &mut fade_out, false, false);
    let first_step = (fade_out[0][0] - last_active[0])
        .abs()
        .max((fade_out[0][1] - last_active[1]).abs());
    assert!(
        first_step < 0.05,
        "expected clickless enable fade-out, got first_step={first_step}"
    );
    assert!(
        fade_out[900..].iter().all(|f| f[0] == 0.0 && f[1] == 0.0),
        "expected zero output after enable fade-out settled"
    );

    // Re-enable with silence: no leaked reverb tail
    let silence = vec![[0.0_f32; 2]; 4096];
    let mut residual = vec![[0.0_f32; 2]; silence.len()];
    rev.process_block(&silence, &mut residual, true, false);
    assert_eq!(
        max_abs(&residual),
        0.0,
        "expected zero residual after re-enable following disable reset"
    );

    // Bypass path
    rev.process_block(&tone, &mut out, true, false);
    assert!(max_abs(&out[2048..]) > 0.01);
    let mut bypass_out = vec![[0.0_f32; 2]; 1024];
    rev.process_block(&silence[..1024], &mut bypass_out, true, true);
    let max_bypass_step = bypass_out
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).abs().max((w[1][1] - w[0][1]).abs()))
        .fold(0.0_f32, f32::max);
    assert!(
        max_bypass_step < 0.05,
        "expected clickless bypass crossfade, got max_step={max_bypass_step}"
    );
    assert!(
        bypass_out[900..].iter().all(|f| f[0] == 0.0 && f[1] == 0.0),
        "expected zero output after bypass settled on silence"
    );

    rev.process_block(&silence, &mut residual, true, false);
    assert_eq!(
        max_abs(&residual),
        0.0,
        "expected zero residual after leaving bypass following reset"
    );
}

#[test]
fn adr0163_i4_group_bypass_reset_clears_reverb_state() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = SAMPLE_RATE;
    cfg.audio.buffer_frames = BLOCK_FRAMES as u32;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));

    let mut rev_node = make_node("n-rev", GraphNodeKind::Reverb, None);
    rev_node
        .params
        .insert("room_size".to_string(), toml::Value::Float(0.9));
    rev_node
        .params
        .insert("pre_delay_ms".to_string(), toml::Value::Float(0.0));
    rev_node
        .params
        .insert("mix_pct".to_string(), toml::Value::Float(100.0));

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("mic")),
            rev_node,
            make_node("n-out", GraphNodeKind::Output, Some("stream")),
        ],
        edges: vec![make_edge("n-in", "grp-rev"), make_edge("grp-rev", "n-out")],
        node_groups: vec![NodeGroupConfig {
            id: "grp-rev".to_string(),
            name: "Reverb Group".to_string(),
            node_ids: vec!["n-rev".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 80.0, y: 0.0 },
        }],
    });
    let cfg = cfg.normalized();
    let mut graph = CompiledAudioGraph::compile(&cfg, BLOCK_FRAMES).unwrap();

    let mut in_buf = vec![[0.0_f32; 2]; BLOCK_FRAMES];
    let mut out_buf = vec![[0.0_f32; 2]; BLOCK_FRAMES];

    // Feed loud signal for enough blocks to fill reverb combs (>1785 samples)
    for b in 0..32 {
        for (i, frame) in in_buf.iter_mut().enumerate() {
            let t = (b * BLOCK_FRAMES + i) as f32 / SAMPLE_RATE as f32;
            let s = (TAU * 440.0 * t).sin() * 0.8;
            *frame = [s, s];
        }
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    }
    assert!(max_abs(&out_buf) > 0.01, "expected active reverb tail");

    // Bypass group and settle wet_mix to 0 -> triggers reset_compiled_node_state
    graph.set_node_group_bypass(0, true);
    in_buf.fill([0.0, 0.0]);
    for _ in 0..10 {
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    }

    // Re-enable group with silence -> strictly zero residual
    graph.set_node_group_bypass(0, false);
    for block in 0..32 {
        out_buf.fill([0.0, 0.0]);
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
        assert_eq!(
            max_abs(&out_buf),
            0.0,
            "block {block}: expected zero residual after group bypass reset"
        );
    }
}

#[test]
fn adr0163_i5_reverb_process_and_param_update_do_not_allocate() {
    let cfg = build_reverb_config(default_reverb_params());
    let mut graph = CompiledAudioGraph::compile(&cfg, BLOCK_FRAMES).unwrap();
    let rev_idx = graph.node_index("n-rev").unwrap();

    let mut rev = ReverbProcessor::from_params(&default_reverb_params(), SAMPLE_RATE);
    let in_buf = vec![[0.25_f32, -0.25_f32]; BLOCK_FRAMES];
    let mut out_buf = vec![[0.0_f32; 2]; BLOCK_FRAMES];

    // Warmup
    {
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    }

    reset_thread_counters();
    set_thread_counting(true);

    graph.set_node_param(rev_idx, GraphNodeParamKey::RoomSize, 0.75);
    graph.set_node_param(rev_idx, GraphNodeParamKey::Damping, 0.35);
    graph.set_node_param(rev_idx, GraphNodeParamKey::PreDelayMs, 25.0);
    graph.set_node_param(rev_idx, GraphNodeParamKey::LowCutHz, 120.0);
    graph.set_node_param(rev_idx, GraphNodeParamKey::StereoWidth, 0.6);
    graph.set_node_param(rev_idx, GraphNodeParamKey::MixPct, 50.0);
    {
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    }
    rev.set_param(GraphNodeParamKey::RoomSize, 0.8);
    rev.process_block(&in_buf, &mut out_buf, true, false);
    rev.reset_dsp_state();

    let allocs = thread_alloc_count();
    set_thread_counting(false);
    assert_eq!(allocs, 0, "expected 0 allocations, got {allocs}");
}

#[test]
fn adr0163_a1_toml_roundtrip_group_arity_and_param_validation() {
    assert_eq!(GraphNodeKind::Reverb.display_name(), "Reverb");
    assert_eq!(GraphNodeKind::Reverb.ports(), (&["in"][..], &["out"][..]));
    assert!(GraphNodeKind::intermediate_kinds().contains(&GraphNodeKind::Reverb));

    let cfg = build_reverb_config(default_reverb_params());
    cfg.validate().expect("valid reverb config");
    assert_eq!(
        CompiledAudioGraph::compile(&cfg, BLOCK_FRAMES)
            .unwrap()
            .latency_frames(),
        0,
        "reverb must report 0 algorithmic latency"
    );

    let toml_text = toml::to_string(&cfg).expect("serialize config");
    assert!(
        toml_text.contains("kind = \"reverb\""),
        "expected kind = \"reverb\" in TOML:\n{toml_text}"
    );
    let roundtrip: VoxidConfig = toml::from_str(&toml_text).expect("deserialize config");
    roundtrip.validate().expect("roundtrip config valid");
    let rt_node = roundtrip
        .graph
        .unwrap()
        .nodes
        .into_iter()
        .find(|n| n.id == "n-rev")
        .unwrap();
    assert_eq!(rt_node.kind, GraphNodeKind::Reverb);

    // Group placement (1-in / 1-out)
    let mut grouped = build_reverb_config(default_reverb_params());
    let g = grouped.graph.as_mut().unwrap();
    g.edges = vec![make_edge("n-in", "grp-rev"), make_edge("grp-rev", "n-out")];
    g.node_groups.push(NodeGroupConfig {
        id: "grp-rev".to_string(),
        name: "Rev Group".to_string(),
        node_ids: vec!["n-rev".to_string()],
        enabled: true,
        bypass: false,
        position: NodePosition { x: 80.0, y: 0.0 },
    });
    grouped.validate().expect("reverb inside group valid");

    // Out-of-range, non-finite, and non-numeric rejections
    let bad_cases: [(&str, toml::Value); 14] = [
        ("room_size", toml::Value::Float(-0.01)),
        ("room_size", toml::Value::Float(1.01)),
        ("room_size", toml::Value::String("big".to_string())),
        ("damping", toml::Value::Float(-0.1)),
        ("damping", toml::Value::Float(1.1)),
        ("pre_delay_ms", toml::Value::Float(-1.0)),
        ("pre_delay_ms", toml::Value::Float(200.1)),
        ("low_cut_hz", toml::Value::Float(19.9)),
        ("low_cut_hz", toml::Value::Float(500.1)),
        ("stereo_width", toml::Value::Float(-0.1)),
        ("stereo_width", toml::Value::Float(1.1)),
        ("mix_pct", toml::Value::Float(-0.1)),
        ("mix_pct", toml::Value::Float(100.1)),
        ("room_size", toml::Value::Float(f64::NAN)),
    ];
    for (key, val) in bad_cases {
        let mut params = default_reverb_params();
        params.insert(key.to_string(), val.clone());
        let bad_cfg = build_reverb_config(params);
        let err = bad_cfg
            .validate()
            .expect_err(&format!("expected error for {key}={val:?}"));
        assert!(
            matches!(
                err,
                voxid::config::ValidationError::InvalidGraph(
                    GraphValidationError::InvalidParameter {
                        key: ref err_key,
                        ..
                    }
                ) if err_key == key
            ),
            "unexpected error for {key}={val:?}: {err:?}"
        );
    }
}

#[test]
fn adr0163_a2_reconciler_emits_live_set_graph_node_param_without_swap() {
    let committed = build_reverb_config(default_reverb_params());
    let rev_idx = CompiledAudioGraph::compile(&committed, BLOCK_FRAMES)
        .unwrap()
        .node_index("n-rev")
        .unwrap();

    let updates = [
        ("room_size", GraphNodeParamKey::RoomSize, 0.8),
        ("damping", GraphNodeParamKey::Damping, 0.3),
        ("pre_delay_ms", GraphNodeParamKey::PreDelayMs, 40.0),
        ("low_cut_hz", GraphNodeParamKey::LowCutHz, 150.0),
        ("stereo_width", GraphNodeParamKey::StereoWidth, 0.4),
        ("mix_pct", GraphNodeParamKey::MixPct, 65.0),
    ];

    for (key_str, key_enum, val) in updates {
        let mut desired = committed.clone();
        let node = desired
            .graph
            .as_mut()
            .unwrap()
            .nodes
            .iter_mut()
            .find(|n| n.id == "n-rev")
            .unwrap();
        node.params
            .insert(key_str.to_string(), toml::Value::Float(val));

        let plan = EngineReconciler::diff(&committed, &desired).unwrap();
        match plan {
            ReconcilePlan::LiveCommands { commands, .. } => {
                assert!(
                    commands.contains(&EngineCommand::SetGraphNodeParam {
                        node_index: rev_idx,
                        key: key_enum,
                        value: val as f32,
                    }),
                    "missing SetGraphNodeParam for {key_str}: {commands:?}"
                );
                assert!(
                    !commands
                        .iter()
                        .any(|c| matches!(c, EngineCommand::SwapCompiledGraph(_))),
                    "must not emit SwapCompiledGraph for {key_str}"
                );
            }
            other => panic!("expected LiveCommands for {key_str}, got {other:?}"),
        }
    }
}
