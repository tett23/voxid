use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, CompiledAudioGraph, EngineCommand, GraphNodeParamKey, RuntimeMode,
};
use voxid::mixer::{StereoFrame, db_to_linear};
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, thread_alloc_count,
    thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn node_cfg(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    params: BTreeMap<String, toml::Value>,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params,
    }
}

fn edge_cfg(from: &str, to: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from.to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: to.to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    }
}

fn single_dsp_config(kind: GraphNodeKind, params: BTreeMap<String, toml::Value>) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), BTreeMap::new()),
            node_cfg("n-dsp", kind, None, params),
            node_cfg(
                "n-out",
                GraphNodeKind::Output,
                Some("out-1"),
                BTreeMap::new(),
            ),
        ],
        edges: vec![edge_cfg("n-in", "n-dsp"), edge_cfg("n-dsp", "n-out")],
        node_groups: Vec::new(),
    });
    cfg
}

fn chain_dsp_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node_cfg("n-in", GraphNodeKind::Input, Some("in-1"), BTreeMap::new()),
            node_cfg("n-comp", GraphNodeKind::Compressor, None, BTreeMap::new()),
            node_cfg("n-lim", GraphNodeKind::Limiter, None, BTreeMap::new()),
            node_cfg("n-gate", GraphNodeKind::NoiseGate, None, BTreeMap::new()),
            node_cfg("n-eq", GraphNodeKind::Equalizer, None, BTreeMap::new()),
            node_cfg(
                "n-out",
                GraphNodeKind::Output,
                Some("out-1"),
                BTreeMap::new(),
            ),
        ],
        edges: vec![
            edge_cfg("n-in", "n-comp"),
            edge_cfg("n-comp", "n-lim"),
            edge_cfg("n-lim", "n-gate"),
            edge_cfg("n-gate", "n-eq"),
            edge_cfg("n-eq", "n-out"),
        ],
        node_groups: Vec::new(),
    });
    cfg
}

fn sine_block(freq_hz: f32, amp: f32, frames: usize, sample_rate: f32) -> Vec<StereoFrame> {
    (0..frames)
        .map(|i| {
            let s = amp * (TAU * freq_hz * (i as f32) / sample_rate).sin();
            [s, s]
        })
        .collect()
}

fn rms(buf: &[StereoFrame]) -> f32 {
    let sum: f32 = buf.iter().map(|[l, r]| 0.5 * (l * l + r * r)).sum();
    (sum / buf.len().max(1) as f32).sqrt()
}

fn peak(buf: &[StereoFrame]) -> f32 {
    buf.iter()
        .fold(0.0_f32, |acc, [l, r]| acc.max(l.abs()).max(r.abs()))
}

#[test]
fn adr0037_i1_a1_zero_alloc_dsp_processing_and_live_param_update() {
    let cfg = chain_dsp_config();
    let mut graph = CompiledAudioGraph::compile(&cfg, 256).unwrap();

    let comp_idx = graph.node_index("n-comp").unwrap();
    let lim_idx = graph.node_index("n-lim").unwrap();
    let gate_idx = graph.node_index("n-gate").unwrap();
    let eq_idx = graph.node_index("n-eq").unwrap();

    let in_buf = sine_block(440.0, 0.5, 256, 48_000.0);
    let mut non_finite_buf = in_buf.clone();
    non_finite_buf[0] = [f32::NAN, f32::INFINITY];
    non_finite_buf[1] = [f32::NEG_INFINITY, f32::NAN];
    let mut out_buf = vec![[0.0_f32, 0.0_f32]; 256];

    reset_thread_counters();
    set_thread_counting(true);

    for _ in 0..8 {
        graph.set_node_param(comp_idx, GraphNodeParamKey::ThresholdDb, -18.0);
        graph.set_node_param(comp_idx, GraphNodeParamKey::Ratio, 4.0);
        graph.set_node_param(lim_idx, GraphNodeParamKey::CeilingDb, -6.0);
        graph.set_node_param(gate_idx, GraphNodeParamKey::ThresholdDb, -50.0);
        graph.set_node_param(eq_idx, GraphNodeParamKey::LowGainDb, 6.0);
        graph.set_node_param(eq_idx, GraphNodeParamKey::MidGainDb, -3.0);
        graph.set_node_param(eq_idx, GraphNodeParamKey::HighGainDb, 3.0);
        graph.process_block(&[&in_buf], &mut [&mut out_buf], 256);
    }

    graph.process_block(&[&non_finite_buf], &mut [&mut out_buf], 256);

    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0, "expected zero heap allocations");
    assert_eq!(
        thread_dealloc_count(),
        0,
        "expected zero heap deallocations"
    );
    assert!(
        out_buf.iter().all(|[l, r]| l.is_finite() && r.is_finite()),
        "all output samples must be finite even on NaN/Inf input"
    );

    // Also verify EngineCommand::SetGraphNodeParam through AudioEngineRuntime without allocation.
    let mut runtime =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();
    let compiled = CompiledAudioGraph::compile(&cfg, 256).unwrap();
    let rt_eq_idx = compiled.node_index("n-eq").unwrap();
    runtime
        .send_command(EngineCommand::SwapCompiledGraph(compiled))
        .unwrap();
    let mut mon_buf = vec![[0.0_f32, 0.0_f32]; 256];
    runtime.process_block(&[&in_buf], &mut [&mut out_buf], &mut mon_buf, 256);

    runtime
        .send_command(EngineCommand::SetGraphNodeParam {
            node_index: rt_eq_idx,
            key: GraphNodeParamKey::LowGainDb,
            value: 12.0,
        })
        .unwrap();

    reset_thread_counters();
    set_thread_counting(true);
    runtime.process_block(&[&in_buf], &mut [&mut out_buf], &mut mon_buf, 256);
    set_thread_counting(false);

    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);
}

#[test]
fn adr0037_i2_a2_compressor_limiter_gate_eq_clamping_and_response() {
    // 1. Compressor: over-threshold attenuation and ratio clamping (100.0 -> 20.0)
    let mut comp_params = BTreeMap::new();
    comp_params.insert("threshold_db".to_string(), toml::Value::Float(-18.0));
    comp_params.insert("ratio".to_string(), toml::Value::Float(4.0));
    comp_params.insert("attack_ms".to_string(), toml::Value::Float(0.1));
    comp_params.insert("release_ms".to_string(), toml::Value::Float(50.0));
    comp_params.insert("makeup_db".to_string(), toml::Value::Float(0.0));

    let mut comp_graph = CompiledAudioGraph::compile(
        &single_dsp_config(GraphNodeKind::Compressor, comp_params),
        512,
    )
    .unwrap();
    let comp_in = vec![[0.5_f32, 0.5_f32]; 512];
    let mut comp_out = vec![[0.0_f32, 0.0_f32]; 512];
    comp_graph.process_block(&[&comp_in], &mut [&mut comp_out], 512);
    assert!(
        peak(&comp_out[256..]) < 0.5,
        "compressor should attenuate 0.5 signal over -18dB threshold, got {}",
        peak(&comp_out[256..])
    );

    // Clamping check: ratio = 100.0 behaves identically to ratio = 20.0
    let mut p_clamp = BTreeMap::new();
    p_clamp.insert("threshold_db".to_string(), toml::Value::Float(-18.0));
    p_clamp.insert("ratio".to_string(), toml::Value::Float(100.0));
    p_clamp.insert("attack_ms".to_string(), toml::Value::Float(0.1));
    p_clamp.insert("release_ms".to_string(), toml::Value::Float(50.0));
    p_clamp.insert("makeup_db".to_string(), toml::Value::Float(0.0));
    let mut g_over =
        CompiledAudioGraph::compile(&single_dsp_config(GraphNodeKind::Compressor, p_clamp), 512)
            .unwrap();

    let mut p_exact = BTreeMap::new();
    p_exact.insert("threshold_db".to_string(), toml::Value::Float(-18.0));
    p_exact.insert("ratio".to_string(), toml::Value::Float(20.0));
    p_exact.insert("attack_ms".to_string(), toml::Value::Float(0.1));
    p_exact.insert("release_ms".to_string(), toml::Value::Float(50.0));
    p_exact.insert("makeup_db".to_string(), toml::Value::Float(0.0));
    let mut g_exact =
        CompiledAudioGraph::compile(&single_dsp_config(GraphNodeKind::Compressor, p_exact), 512)
            .unwrap();

    let mut out_over = vec![[0.0_f32, 0.0_f32]; 512];
    let mut out_exact = vec![[0.0_f32, 0.0_f32]; 512];
    g_over.process_block(&[&comp_in], &mut [&mut out_over], 512);
    g_exact.process_block(&[&comp_in], &mut [&mut out_exact], 512);
    assert_eq!(out_over, out_exact);

    // 2. Limiter: ceiling_db = -6.0 limits full-scale 1.0 sine wave
    let mut lim_params = BTreeMap::new();
    lim_params.insert("ceiling_db".to_string(), toml::Value::Float(-6.0));
    lim_params.insert("release_ms".to_string(), toml::Value::Float(50.0));
    let mut lim_graph =
        CompiledAudioGraph::compile(&single_dsp_config(GraphNodeKind::Limiter, lim_params), 512)
            .unwrap();
    let lim_in = sine_block(1000.0, 1.0, 512, 48_000.0);
    let mut lim_out = vec![[0.0_f32, 0.0_f32]; 512];
    lim_graph.process_block(&[&lim_in], &mut [&mut lim_out], 512);
    let ceiling_lin = db_to_linear(-6.0);
    assert!(
        peak(&lim_out) <= ceiling_lin + 1e-4,
        "limiter peak {} exceeded ceiling {}",
        peak(&lim_out),
        ceiling_lin
    );

    // 3. NoiseGate: -50 dBFS attenuated, -6 dBFS passes
    let mut gate_params = BTreeMap::new();
    gate_params.insert("threshold_db".to_string(), toml::Value::Float(-20.0));
    gate_params.insert("attack_ms".to_string(), toml::Value::Float(0.5));
    gate_params.insert("release_ms".to_string(), toml::Value::Float(10.0));
    let mut gate_graph = CompiledAudioGraph::compile(
        &single_dsp_config(GraphNodeKind::NoiseGate, gate_params),
        1024,
    )
    .unwrap();

    let low_amp = db_to_linear(-50.0);
    let low_in = vec![[low_amp, low_amp]; 1024];
    let mut low_out = vec![[0.0_f32, 0.0_f32]; 1024];
    gate_graph.process_block(&[&low_in], &mut [&mut low_out], 1024);
    assert!(
        rms(&low_out[512..]) < low_amp * 0.2,
        "noise gate should attenuate -50 dBFS signal"
    );

    let high_amp = db_to_linear(-6.0);
    let high_in = vec![[high_amp, high_amp]; 1024];
    let mut high_out = vec![[0.0_f32, 0.0_f32]; 1024];
    gate_graph.process_block(&[&high_in], &mut [&mut high_out], 1024);
    assert!(
        rms(&high_out[512..]) > high_amp * 0.9,
        "noise gate should pass -6 dBFS signal"
    );

    // 4. Equalizer: 3-band boost & cut at 100 Hz / 1 kHz / 8 kHz
    for (key, freq) in [
        (GraphNodeParamKey::LowGainDb, 100.0_f32),
        (GraphNodeParamKey::MidGainDb, 1000.0_f32),
        (GraphNodeParamKey::HighGainDb, 8000.0_f32),
    ] {
        let mut eq_graph = CompiledAudioGraph::compile(
            &single_dsp_config(GraphNodeKind::Equalizer, BTreeMap::new()),
            2048,
        )
        .unwrap();
        let eq_idx = eq_graph.node_index("n-dsp").unwrap();
        let eq_in = sine_block(freq, 0.25, 2048, 48_000.0);
        let in_rms = rms(&eq_in[1024..]);

        let mut boost_out = vec![[0.0_f32, 0.0_f32]; 2048];
        eq_graph.set_node_param(eq_idx, key, 12.0);
        eq_graph.process_block(&[&eq_in], &mut [&mut boost_out], 2048);
        assert!(
            rms(&boost_out[1024..]) > in_rms * 1.5,
            "EQ {key:?} +12dB should boost {freq}Hz"
        );

        let mut cut_out = vec![[0.0_f32, 0.0_f32]; 2048];
        eq_graph.set_node_param(eq_idx, key, -12.0);
        eq_graph.process_block(&[&eq_in], &mut [&mut cut_out], 2048);
        assert!(
            rms(&cut_out[1024..]) < in_rms * 0.65,
            "EQ {key:?} -12dB should cut {freq}Hz"
        );

        // Bypass -> clean pass-through once crossfade ramp settles (ADR 0133)
        eq_graph.set_node_bypass(eq_idx, true);
        let mut byp_out = vec![[0.0_f32, 0.0_f32]; 2048];
        eq_graph.process_block(&[&eq_in], &mut [&mut byp_out], 2048);
        assert_eq!(&byp_out[1024..], &eq_in[1024..]);

        // Disabled -> silence once ramp settles (ADR 0133)
        eq_graph.set_node_enabled(eq_idx, false);
        let mut dis_out = vec![[0.0_f32, 0.0_f32]; 2048];
        eq_graph.process_block(&[&eq_in], &mut [&mut dis_out], 2048);
        assert!(dis_out[1024..].iter().all(|&f| f == [0.0, 0.0]));
    }
}
