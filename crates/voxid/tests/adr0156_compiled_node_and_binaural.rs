use std::collections::BTreeMap;
use std::f32::consts::TAU;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    InputChannelMode, InputDevice, NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
};
use voxid::engine::CompiledAudioGraph;
use voxid::mixer::StereoFrame;

const SAMPLE_RATE: u32 = 48_000;
const BLOCK_FRAMES: usize = 128;

struct SineGen {
    phase: f32,
    freq_hz: f32,
    amp: f32,
}

impl SineGen {
    fn new(freq_hz: f32, amp: f32) -> Self {
        Self {
            phase: 0.0,
            freq_hz,
            amp,
        }
    }

    fn fill(&mut self, buf: &mut [StereoFrame]) {
        let inc = TAU * self.freq_hz / SAMPLE_RATE as f32;
        for frame in buf.iter_mut() {
            let s = self.amp * self.phase.sin();
            *frame = [s, s];
            self.phase = (self.phase + inc) % TAU;
        }
    }
}

fn measure_continuity(samples: &[StereoFrame]) -> (f32, f32) {
    let mut max_peak = 0.0_f32;
    let mut max_diff = 0.0_f32;
    for (i, frame) in samples.iter().enumerate() {
        max_peak = max_peak.max(frame[0].abs()).max(frame[1].abs());
        if i > 0 {
            let dl = (frame[0] - samples[i - 1][0]).abs();
            let dr = (frame[1] - samples[i - 1][1]).abs();
            max_diff = max_diff.max(dl).max(dr);
        }
    }
    (max_peak, max_diff)
}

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

fn build_routing_graph_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = SAMPLE_RATE;
    cfg.audio.buffer_frames = BLOCK_FRAMES as u32;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("mic")),
            make_node("n-split", GraphNodeKind::Splitter, None),
            make_node("n-mix", GraphNodeKind::Mixer, None),
            make_node("n-out", GraphNodeKind::Output, Some("stream")),
        ],
        edges: vec![
            make_edge("n-in", "n-split"),
            make_edge("n-split", "n-mix"),
            make_edge("n-mix", "n-out"),
        ],
        node_groups: Vec::new(),
    });
    cfg.normalized()
}

#[test]
fn adr0156_a1_i1_compiled_routing_nodes_ramp_smoothly_on_enable_toggle() {
    let cfg = build_routing_graph_config();
    // Max single-sample step for 0.5 amp 440Hz sine at 48kHz is ~0.0288; ramp adds at most ~0.0021.
    let max_allowed_step = 0.05_f32;

    for target_id in ["n-in", "n-split", "n-mix", "n-out"] {
        let mut graph = CompiledAudioGraph::compile(&cfg, BLOCK_FRAMES).unwrap();
        let target_idx = graph
            .node_index(target_id)
            .unwrap_or_else(|| panic!("missing node {target_id}"));

        let mut sine = SineGen::new(440.0, 0.5);
        let mut in_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
        let mut out_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
        let mut recorded = Vec::with_capacity(32 * BLOCK_FRAMES);

        // Active warmup
        for _ in 0..8 {
            sine.fill(&mut in_buf);
            out_buf.fill([0.0, 0.0]);
            let inputs: [&[StereoFrame]; 1] = [&in_buf];
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
            recorded.extend_from_slice(outputs[0]);
        }

        // Disable -> must ramp down smoothly, not step to 0 in 1 sample
        graph.set_node_enabled(target_idx, false);
        for _ in 0..8 {
            sine.fill(&mut in_buf);
            out_buf.fill([0.0, 0.0]);
            let inputs: [&[StereoFrame]; 1] = [&in_buf];
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
            recorded.extend_from_slice(outputs[0]);
        }

        // Verify settled to silence
        let tail = &recorded[recorded.len() - BLOCK_FRAMES..];
        assert!(
            tail.iter().all(|f| f[0].abs() < 1e-6 && f[1].abs() < 1e-6),
            "{target_id}: expected silence after disable ramp settled"
        );

        // Re-enable -> must ramp up smoothly
        graph.set_node_enabled(target_idx, true);
        for _ in 0..8 {
            sine.fill(&mut in_buf);
            out_buf.fill([0.0, 0.0]);
            let inputs: [&[StereoFrame]; 1] = [&in_buf];
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
            recorded.extend_from_slice(outputs[0]);
        }

        let reenabled_tail = &recorded[recorded.len() - BLOCK_FRAMES..];
        let tail_peak = reenabled_tail
            .iter()
            .map(|f| f[0].abs().max(f[1].abs()))
            .fold(0.0_f32, f32::max);
        assert!(
            tail_peak > 0.4,
            "{target_id}: expected re-enabled tail peak > 0.4, got {tail_peak}"
        );

        let (peak, max_diff) = measure_continuity(&recorded);
        assert!(
            peak > 0.4 && peak <= 0.55,
            "{target_id}: unexpected peak {peak}"
        );
        assert!(
            max_diff <= max_allowed_step,
            "{target_id}: click/step discontinuity detected: max_diff={max_diff} > {max_allowed_step}"
        );
    }
}

#[test]
fn adr0156_a2_i2_compiled_routing_nodes_bypass_semantics() {
    // 1. Input with LeftOnly routing: active outputs [L, L], bypassed outputs raw stereo [L, R].
    let mut cfg = build_routing_graph_config();
    cfg.inputs[0].channel_mode = InputChannelMode::MonoL;
    let mut graph = CompiledAudioGraph::compile(&cfg, BLOCK_FRAMES).unwrap();
    let in_idx = graph.node_index("n-in").unwrap();

    let mut in_buf = vec![[0.6_f32, -0.4_f32]; BLOCK_FRAMES];
    let mut out_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];

    // Active: LeftOnly -> [0.6, 0.6]
    {
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
        let last = outputs[0][BLOCK_FRAMES - 1];
        assert!(
            (last[0] - 0.6).abs() < 1e-4 && (last[1] - 0.6).abs() < 1e-4,
            "expected LeftOnly [0.6, 0.6], got {last:?}"
        );
    }

    // Bypass Input -> settles to raw stereo [0.6, -0.4]
    graph.set_node_bypass(in_idx, true);
    for _ in 0..8 {
        in_buf.fill([0.6, -0.4]);
        out_buf.fill([0.0, 0.0]);
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    }
    let bypassed_in = out_buf[BLOCK_FRAMES - 1];
    assert!(
        (bypassed_in[0] - 0.6).abs() < 1e-4 && (bypassed_in[1] - (-0.4)).abs() < 1e-4,
        "Input bypass must pass raw stereo [0.6, -0.4], got {bypassed_in:?}"
    );
    graph.set_node_bypass(in_idx, false);
    for _ in 0..8 {
        out_buf.fill([0.0, 0.0]);
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    }

    // 2. Splitter, Mixer, Output with bypass=true must still pass signal through.
    for node_id in ["n-split", "n-mix", "n-out"] {
        let idx = graph.node_index(node_id).unwrap();
        graph.set_node_bypass(idx, true);
        for _ in 0..8 {
            out_buf.fill([0.0, 0.0]);
            let inputs: [&[StereoFrame]; 1] = [&in_buf];
            let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
            graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
        }
        let last = out_buf[BLOCK_FRAMES - 1];
        assert!(
            (last[0] - 0.6).abs() < 1e-4 && (last[1] - 0.6).abs() < 1e-4,
            "{node_id} with bypass=true must pass signal, got {last:?}"
        );
        graph.set_node_bypass(idx, false);
    }
}

#[test]
fn adr0156_a3_i3_group_bypass_resets_binaural_dsp_state() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = SAMPLE_RATE;
    cfg.audio.buffer_frames = BLOCK_FRAMES as u32;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));

    let mut bin_node = make_node("n-bin", GraphNodeKind::BinauralPanner, None);
    bin_node
        .params
        .insert("azimuth_deg".to_string(), toml::Value::Float(90.0));
    bin_node
        .params
        .insert("distance_m".to_string(), toml::Value::Float(2.0));

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("mic")),
            bin_node,
            make_node("n-out", GraphNodeKind::Output, Some("stream")),
        ],
        edges: vec![make_edge("n-in", "grp-bin"), make_edge("grp-bin", "n-out")],
        node_groups: vec![NodeGroupConfig {
            id: "grp-bin".to_string(),
            name: "Binaural Group".to_string(),
            node_ids: vec!["n-bin".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 80.0, y: 0.0 },
        }],
    });
    let cfg = cfg.normalized();
    let mut graph = CompiledAudioGraph::compile(&cfg, BLOCK_FRAMES).unwrap();
    let grp_idx = 0;

    let mut sine = SineGen::new(440.0, 0.8);
    let mut in_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];
    let mut out_buf = vec![[0.0, 0.0]; BLOCK_FRAMES];

    // Feed signal so BinauralPanner delay_ring / hrir_history / filters are populated
    for _ in 0..8 {
        sine.fill(&mut in_buf);
        out_buf.fill([0.0, 0.0]);
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    }

    // Bypass the group and let wet_mix settle to 0 -> triggers reset_compiled_node_state
    graph.set_node_group_bypass(grp_idx, true);
    in_buf.fill([0.0, 0.0]);
    for _ in 0..10 {
        out_buf.fill([0.0, 0.0]);
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
    }

    // Un-bypass with silence input -> output must be strictly zero (no stale delay/HRIR tail)
    graph.set_node_group_bypass(grp_idx, false);
    for block in 0..4 {
        out_buf.fill([0.0, 0.0]);
        let inputs: [&[StereoFrame]; 1] = [&in_buf];
        let mut outputs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        graph.process_block(&inputs, &mut outputs, BLOCK_FRAMES);
        let max_residual = out_buf
            .iter()
            .flat_map(|f| [f[0].abs(), f[1].abs()])
            .fold(0.0_f32, f32::max);
        assert!(
            max_residual < 1e-6,
            "block {block}: expected zero residual after group bypass reset, got {max_residual}"
        );
    }
}
