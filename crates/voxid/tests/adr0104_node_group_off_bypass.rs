//! Integration and zero-allocation tests for ADR 0104:
//! group and in-group node OFF auto-bypass (docs/adr/0104-node-group-off-bypasses-remove-byp-button.md).

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig, default_group_position,
};
use voxid::engine::CompiledAudioGraph;
use voxid::profiler::ThreadKind;
use voxid::profiler::alloc::{
    CountingAllocator, reset_thread_counters, set_thread_counting, set_thread_kind,
    thread_alloc_count, thread_dealloc_count,
};

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

fn make_base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg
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

fn make_gain_node(id: &str, gain_db: f64, enabled: bool, bypass: bool) -> GraphNodeConfig {
    let mut node = make_node(id, GraphNodeKind::GainPan, None);
    node.enabled = enabled;
    node.bypass = bypass;
    node.params
        .insert("gain_db".to_string(), toml::Value::Float(gain_db));
    node
}

fn make_edge(from_id: &str, from_port: &str, to_id: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_id.to_string(),
            port: from_port.to_string(),
        },
        to: GraphPortRef {
            node_id: to_id.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

fn make_group(
    id: &str,
    name: &str,
    node_ids: Vec<&str>,
    enabled: bool,
    bypass: bool,
) -> NodeGroupConfig {
    NodeGroupConfig {
        id: id.to_string(),
        name: name.to_string(),
        node_ids: node_ids.into_iter().map(str::to_string).collect(),
        enabled,
        bypass,
        position: default_group_position(),
    }
}

fn assert_zero_alloc_process_block(
    compiled: &mut CompiledAudioGraph,
    in_buf: &[[f32; 2]; 128],
    out_buf: &mut [[f32; 2]; 128],
) {
    let inputs: [&[[f32; 2]]; 1] = [in_buf];
    // Warm up once outside counting if needed, then verify zero allocs across blocks.
    set_thread_kind(ThreadKind::AudioRealtime);
    reset_thread_counters();
    set_thread_counting(true);

    for _ in 0..8 {
        let mut outputs: [&mut [[f32; 2]]; 1] = [out_buf];
        compiled.process_block(&inputs, &mut outputs, 128);
    }

    set_thread_counting(false);
    set_thread_kind(ThreadKind::Other);

    assert_eq!(thread_alloc_count(), 0);
    assert_eq!(thread_dealloc_count(), 0);
}

#[test]
fn adr0104_i1_a1_empty_group_off_bypasses() {
    let mut cfg = make_base_config();
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "grp-empty", "in"),
            make_edge("grp-empty", "out", "n-out", "in"),
        ],
        node_groups: vec![make_group("grp-empty", "Empty", vec![], false, false)],
    });

    let mut compiled = CompiledAudioGraph::compile(&cfg, 128).expect("compile");
    let in_buf = [[0.3_f32, -0.4_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];

    assert_zero_alloc_process_block(&mut compiled, &in_buf, &mut out_buf);
    for (i, frame) in out_buf.iter().enumerate() {
        assert!(
            (frame[0] - in_buf[i][0]).abs() < 1e-6 && (frame[1] - in_buf[i][1]).abs() < 1e-6,
            "empty disabled group must pass input through at frame {i}: {frame:?}"
        );
    }
}

#[test]
fn adr0104_i2_a1_group_and_member_off_bypass_with_legacy_compat() {
    let in_buf = [[0.25_f32, -0.25_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];

    // 1. Non-empty group [GainPan(+6 dB)] with enabled = false, bypass = false passes input through.
    let mut cfg_group_off = make_base_config();
    cfg_group_off.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_gain_node("n-gain", 6.0, true, false),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "grp-fx", "in"),
            make_edge("grp-fx", "out", "n-out", "in"),
        ],
        node_groups: vec![make_group("grp-fx", "FX", vec!["n-gain"], false, false)],
    });

    let mut compiled_group_off = CompiledAudioGraph::compile(&cfg_group_off, 128).expect("compile");
    assert_zero_alloc_process_block(&mut compiled_group_off, &in_buf, &mut out_buf);
    for (i, frame) in out_buf.iter().enumerate() {
        assert!(
            (frame[0] - in_buf[i][0]).abs() < 1e-6 && (frame[1] - in_buf[i][1]).abs() < 1e-6,
            "disabled non-empty group must bypass DSP at frame {i}: {frame:?}"
        );
    }

    // 2. Legacy config.toml with group enabled = true, bypass = true also passes input through.
    let legacy_graph_toml = r#"
[[nodes]]
id = "n-in"
kind = "input"
device_id = "in-1"
enabled = true
bypass = false
position = { x = 0.0, y = 0.0 }

[[nodes]]
id = "n-gain"
kind = "gain_pan"
enabled = true
bypass = false
position = { x = 100.0, y = 0.0 }
[nodes.params]
gain_db = 6.0

[[nodes]]
id = "n-out"
kind = "output"
device_id = "out-1"
enabled = true
bypass = false
position = { x = 200.0, y = 0.0 }

[[edges]]
from = { node_id = "n-in", port = "out" }
to = { node_id = "grp-fx", port = "in" }
enabled = true

[[edges]]
from = { node_id = "grp-fx", port = "out" }
to = { node_id = "n-out", port = "in" }
enabled = true

[[node_groups]]
id = "grp-fx"
name = "FX"
node_ids = ["n-gain"]
enabled = true
bypass = true
"#;
    let mut legacy_cfg = make_base_config();
    legacy_cfg.graph = Some(toml::from_str(legacy_graph_toml).expect("parse legacy graph toml"));
    let mut compiled_legacy =
        CompiledAudioGraph::compile(&legacy_cfg, 128).expect("compile legacy");
    out_buf.fill([0.0, 0.0]);
    assert_zero_alloc_process_block(&mut compiled_legacy, &in_buf, &mut out_buf);
    for (i, frame) in out_buf.iter().enumerate() {
        assert!(
            (frame[0] - in_buf[i][0]).abs() < 1e-6 && (frame[1] - in_buf[i][1]).abs() < 1e-6,
            "legacy bypass=true group must pass input through at frame {i}: {frame:?}"
        );
    }

    // 3. Group [GainPan(+6 dB), GainPan(-6 dB)] with first node enabled = false:
    //    first node is bypassed, second node applies -6 dB.
    let mut cfg_member_off = make_base_config();
    cfg_member_off.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_gain_node("n-gain-plus", 6.0, false, false),
            make_gain_node("n-gain-minus", -6.0, true, false),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "grp-fx", "in"),
            make_edge("grp-fx", "out", "n-out", "in"),
        ],
        node_groups: vec![make_group(
            "grp-fx",
            "FX",
            vec!["n-gain-plus", "n-gain-minus"],
            true,
            false,
        )],
    });

    let mut compiled_member_off =
        CompiledAudioGraph::compile(&cfg_member_off, 128).expect("compile member off");
    out_buf.fill([0.0, 0.0]);
    assert_zero_alloc_process_block(&mut compiled_member_off, &in_buf, &mut out_buf);

    // Reference graph with only the active second member GainPan(-6 dB): outputs must match.
    let mut cfg_ref = make_base_config();
    cfg_ref.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_gain_node("n-gain-minus", -6.0, true, false),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "n-gain-minus", "in"),
            make_edge("n-gain-minus", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    });
    let mut compiled_ref = CompiledAudioGraph::compile(&cfg_ref, 128).expect("compile ref");
    let mut ref_buf = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];
    for _ in 0..8 {
        let mut outputs: [&mut [[f32; 2]]; 1] = [&mut ref_buf];
        compiled_ref.process_block(&inputs, &mut outputs, 128);
    }

    for (i, (got, expected)) in out_buf.iter().zip(ref_buf.iter()).enumerate() {
        assert!(
            (got[0] - expected[0]).abs() < 1e-6 && (got[1] - expected[1]).abs() < 1e-6,
            "first member OFF must bypass only itself and match GainPan(-6 dB) at frame {i}: got {got:?}, expected {expected:?}"
        );
    }
    assert!(
        (out_buf[127][0] - in_buf[127][0]).abs() > 0.05,
        "second member GainPan(-6 dB) must actually attenuate the signal"
    );
}

#[test]
fn adr0104_i3_a1_standalone_node_off_remains_muted() {
    let in_buf = [[0.25_f32, -0.25_f32]; 128];
    let mut out_buf = [[1.0_f32, 1.0_f32]; 128];

    // Standalone GainPan(+6 dB) with enabled = false must output silence [0.0, 0.0].
    let mut cfg = make_base_config();
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_gain_node("n-standalone", 6.0, false, false),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "n-standalone", "in"),
            make_edge("n-standalone", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    });

    let mut compiled = CompiledAudioGraph::compile(&cfg, 128).expect("compile");
    assert_zero_alloc_process_block(&mut compiled, &in_buf, &mut out_buf);
    assert!(
        out_buf.iter().all(|f| f[0] == 0.0 && f[1] == 0.0),
        "standalone disabled node must remain muted"
    );

    // Standalone GainPan(+6 dB) with enabled = true, bypass = true must pass input through.
    cfg.graph.as_mut().unwrap().nodes[1].enabled = true;
    cfg.graph.as_mut().unwrap().nodes[1].bypass = true;
    let mut compiled_byp = CompiledAudioGraph::compile(&cfg, 128).expect("compile bypass");
    out_buf.fill([0.0, 0.0]);
    assert_zero_alloc_process_block(&mut compiled_byp, &in_buf, &mut out_buf);
    for (i, frame) in out_buf.iter().enumerate() {
        assert!(
            (frame[0] - in_buf[i][0]).abs() < 1e-6 && (frame[1] - in_buf[i][1]).abs() < 1e-6,
            "standalone bypassed node must pass input through at frame {i}: {frame:?}"
        );
    }
}
