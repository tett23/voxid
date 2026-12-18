//! Tests for ADR 0095: legacy ADR 0061 Input-member node group and direct-edge migration
//! (docs/adr/0095-migrate-legacy-adr0061-input-node-groups.md).
#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
#[cfg(feature = "fs")]
use std::fs as std_fs;
#[cfg(feature = "fs")]
use std::path::PathBuf;
#[cfg(feature = "fs")]
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GraphValidationError, InputDevice, NodeGroupConfig, NodePosition, OutputDevice, VoxidConfig,
    default_group_position,
};
use voxid::engine::CompiledAudioGraph;
#[cfg(feature = "fs")]
use voxid::fs;

#[cfg(feature = "fs")]
fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0095-{label}-{}-{n}", std::process::id()));
    std_fs::create_dir_all(&dir).expect("create temp dir");
    dir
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

fn make_edge(from_node: &str, from_port: &str, to_node: &str, to_port: &str) -> GraphEdgeConfig {
    GraphEdgeConfig {
        from: GraphPortRef {
            node_id: from_node.to_string(),
            port: from_port.to_string(),
        },
        to: GraphPortRef {
            node_id: to_node.to_string(),
            port: to_port.to_string(),
        },
        enabled: true,
    }
}

fn make_base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-4", "Mic 4"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg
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

#[test]
fn adr0095_i1_validate_and_sort_still_rejects_input_and_direct_edges() {
    let cfg = make_base_config();

    // Direct struct construction with Input member (bypassing from_toml_str migration)
    let graph_with_input = AudioGraphConfig {
        nodes: vec![
            make_node("in-in-4", GraphNodeKind::Input, Some("in-4")),
            make_node("n-gate", GraphNodeKind::NoiseGate, None),
            make_node("out-out-1", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("in-in-4", "out", "grp-1", "in"),
            make_edge("grp-1", "out", "out-out-1", "in"),
        ],
        node_groups: vec![make_group(
            "grp-1",
            "Legacy Group",
            vec!["in-in-4", "n-gate"],
            true,
            false,
        )],
    };
    let err = graph_with_input
        .validate_and_sort(&cfg.inputs, &cfg.outputs)
        .expect_err("Input in node_group must still be rejected");
    assert!(matches!(
        err,
        GraphValidationError::IncompatibleGroupNodeArity {
            ref group_id,
            ref node_id,
            kind: GraphNodeKind::Input,
        } if group_id == "grp-1" && node_id == "in-in-4"
    ));

    // Direct struct construction with direct edge to group member
    let graph_with_direct_edge = AudioGraphConfig {
        nodes: vec![
            make_node("in-in-4", GraphNodeKind::Input, Some("in-4")),
            make_node("n-gate", GraphNodeKind::NoiseGate, None),
            make_node("out-out-1", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("in-in-4", "out", "n-gate", "in"),
            make_edge("n-gate", "out", "out-out-1", "in"),
        ],
        node_groups: vec![make_group("grp-1", "FX", vec!["n-gate"], true, false)],
    };
    let err = graph_with_direct_edge
        .validate_and_sort(&cfg.inputs, &cfg.outputs)
        .expect_err("Direct edge to group member must still be rejected");
    assert!(matches!(
        err,
        GraphValidationError::GroupMemberDirectEdge {
            ref group_id,
            ref node_id,
        } if group_id == "grp-1" && node_id == "n-gate"
    ));
}

#[test]
fn adr0095_i2_a1_a2_migrates_input_member_and_rewires_edges() {
    // Legacy ADR 0061 config.toml with Input node `in-in-4` inside `grp-1`,
    // `node_ids` listed in reverse signal order (`[n-comp, n-gate, in-in-4]`),
    // and direct edges `in-in-4 -> n-gate -> n-comp -> out-out-1`.
    let base_toml = make_base_config().to_toml_string().expect("serialize base");
    let legacy_toml = format!(
        "{base_toml}\n{}",
        r#"
[graph]
[[graph.nodes]]
id = "in-in-4"
kind = "input"
device_id = "in-4"
enabled = true
[graph.nodes.position]
x = 40.0
y = 120.0

[[graph.nodes]]
id = "n-gate"
kind = "noise_gate"
enabled = true
[graph.nodes.position]
x = 200.0
y = 120.0

[[graph.nodes]]
id = "n-comp"
kind = "compressor"
enabled = true
[graph.nodes.position]
x = 360.0
y = 120.0

[[graph.nodes]]
id = "out-out-1"
kind = "output"
device_id = "out-1"
enabled = true
[graph.nodes.position]
x = 520.0
y = 120.0

[[graph.edges]]
[graph.edges.from]
node_id = "in-in-4"
port = "out"
[graph.edges.to]
node_id = "n-gate"
port = "in"

[[graph.edges]]
[graph.edges.from]
node_id = "n-gate"
port = "out"
[graph.edges.to]
node_id = "n-comp"
port = "in"

[[graph.edges]]
[graph.edges.from]
node_id = "n-comp"
port = "out"
[graph.edges.to]
node_id = "out-out-1"
port = "in"

[[graph.node_groups]]
id = "grp-1"
name = "Voice Chain"
node_ids = ["n-comp", "n-gate", "in-in-4"]
enabled = true
bypass = false
"#
    );

    // VoxidConfig::from_toml_str path (works without `fs` feature)
    let parsed = VoxidConfig::from_toml_str(&legacy_toml).expect("from_toml_str should succeed");
    let parsed_graph = parsed.graph.as_ref().expect("graph should exist");
    assert_eq!(parsed_graph.node_groups.len(), 1);
    assert_eq!(
        parsed_graph.node_groups[0].node_ids,
        vec!["n-gate".to_string(), "n-comp".to_string()],
        "Input must be excluded and DSP nodes ordered upstream-to-downstream"
    );
    assert_eq!(
        parsed_graph.edges,
        vec![
            make_edge("in-in-4", "out", "grp-1", "in"),
            make_edge("grp-1", "out", "out-out-1", "in"),
        ]
    );
    assert!(parsed.validate().is_ok());

    #[cfg(feature = "fs")]
    {
        let dir = temp_dir("a1-a2");
        let config_path = dir.join("config.toml");
        std_fs::write(&config_path, &legacy_toml).expect("write legacy config.toml");

        // A1: fs::load_config succeeds without error
        let loaded = fs::load_config(&config_path)
            .expect("load_config should succeed")
            .expect("config should exist");
        assert_eq!(loaded.graph, parsed.graph);

        // Ensure disk file was NOT overwritten on load
        let raw_after_load = std_fs::read_to_string(&config_path).expect("read raw config");
        assert_eq!(raw_after_load, legacy_toml);

        // A2: save_config and reload preserves identical normalized graph structure and routing
        fs::save_config(&config_path, &loaded).expect("save migrated config");
        let reloaded = fs::load_config(&config_path)
            .expect("reload migrated config")
            .expect("config should exist");
        assert_eq!(
            reloaded.graph,
            loaded.graph.as_ref().map(AudioGraphConfig::normalized)
        );

        let _ = std_fs::remove_dir_all(&dir);
    }
}

#[test]
fn adr0095_i2_migrates_input_only_group_to_empty_passthrough_group() {
    let legacy_graph_toml = r#"
[[nodes]]
id = "in-in-4"
kind = "input"
device_id = "in-4"
enabled = true
[nodes.position]
x = 40.0
y = 120.0

[[nodes]]
id = "out-out-1"
kind = "output"
device_id = "out-1"
enabled = true
[nodes.position]
x = 400.0
y = 120.0

[[edges]]
[edges.from]
node_id = "in-in-4"
port = "out"
[edges.to]
node_id = "out-out-1"
port = "in"

[[node_groups]]
id = "grp-input-only"
name = "Input Only"
node_ids = ["in-in-4"]
enabled = true
bypass = false
"#;

    let graph = AudioGraphConfig::from_toml_str(legacy_graph_toml).expect("parse graph");
    assert_eq!(graph.node_groups.len(), 1);
    assert!(graph.node_groups[0].node_ids.is_empty());
    assert_eq!(
        graph.edges,
        vec![
            make_edge("in-in-4", "out", "grp-input-only", "in"),
            make_edge("grp-input-only", "out", "out-out-1", "in"),
        ]
    );

    let mut cfg = make_base_config();
    cfg.graph = Some(graph);
    assert!(cfg.validate().is_ok());
}

#[test]
fn adr0095_i3_migration_is_idempotent_on_adr0091_graph() {
    let adr0091_toml = r#"
[[nodes]]
id = "in-in-4"
kind = "input"
device_id = "in-4"
enabled = true
[nodes.position]
x = 40.0
y = 120.0

[[nodes]]
id = "n-gain"
kind = "gain_pan"
enabled = true
[nodes.position]
x = 200.0
y = 120.0

[[nodes]]
id = "out-out-1"
kind = "output"
device_id = "out-1"
enabled = true
[nodes.position]
x = 400.0
y = 120.0

[[edges]]
[edges.from]
node_id = "in-in-4"
port = "out"
[edges.to]
node_id = "grp-1"
port = "in"

[[edges]]
[edges.from]
node_id = "grp-1"
port = "out"
[edges.to]
node_id = "out-out-1"
port = "in"

[[node_groups]]
id = "grp-1"
name = "FX"
node_ids = ["n-gain"]
enabled = true
bypass = false
"#;

    let mut graph = AudioGraphConfig::from_toml_str(adr0091_toml).expect("parse adr0091 graph");
    let snapshot = graph.clone();
    assert!(!graph.migrate_legacy_node_groups());
    assert_eq!(graph, snapshot);

    let mut empty_groups_graph = AudioGraphConfig {
        nodes: vec![
            make_node("in-in-4", GraphNodeKind::Input, Some("in-4")),
            make_node("out-out-1", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![make_edge("in-in-4", "out", "out-out-1", "in")],
        node_groups: Vec::new(),
    };
    let empty_snapshot = empty_groups_graph.clone();
    assert!(!empty_groups_graph.migrate_legacy_node_groups());
    assert_eq!(empty_groups_graph, empty_snapshot);
}

#[test]
fn adr0095_a3_compiled_graph_preserves_routing_and_group_bypass() {
    let base_toml = make_base_config().to_toml_string().expect("serialize base");
    let legacy_toml = format!(
        "{base_toml}\n{}",
        r#"
[graph]
[[graph.nodes]]
id = "in-in-4"
kind = "input"
device_id = "in-4"
enabled = true
[graph.nodes.position]
x = 40.0
y = 120.0

[[graph.nodes]]
id = "n-gain"
kind = "gain_pan"
enabled = true
[graph.nodes.position]
x = 200.0
y = 120.0
[graph.nodes.params]
gain_db = 6.0

[[graph.nodes]]
id = "out-out-1"
kind = "output"
device_id = "out-1"
enabled = true
[graph.nodes.position]
x = 400.0
y = 120.0

[[graph.edges]]
[graph.edges.from]
node_id = "in-in-4"
port = "out"
[graph.edges.to]
node_id = "n-gain"
port = "in"

[[graph.edges]]
[graph.edges.from]
node_id = "n-gain"
port = "out"
[graph.edges.to]
node_id = "out-out-1"
port = "in"

[[graph.node_groups]]
id = "grp-1"
name = "Gain Group"
node_ids = ["n-gain", "in-in-4"]
enabled = true
bypass = false
"#
    );

    let mut cfg = VoxidConfig::from_toml_str(&legacy_toml).expect("parse legacy config");
    let in_buf = [[0.2_f32, -0.2_f32]; 64];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 64];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];

    // Normal execution: +6dB gain applied
    let mut compiled = CompiledAudioGraph::compile(&cfg, 64).expect("compile migrated graph");
    {
        let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
        compiled.process_block(&inputs, &mut outputs, 64);
    }
    assert!(out_buf.iter().any(|f| (f[0] - in_buf[0][0]).abs() > 0.05));

    // BYP: bypasses DSP and passes input straight through
    cfg.graph.as_mut().unwrap().node_groups[0].bypass = true;
    let mut compiled_byp = CompiledAudioGraph::compile(&cfg, 64).expect("compile bypass");
    out_buf.fill([0.0, 0.0]);
    {
        let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
        compiled_byp.process_block(&inputs, &mut outputs, 64);
    }
    for (i, f) in out_buf.iter().enumerate() {
        assert!((f[0] - in_buf[i][0]).abs() < 1e-6);
        assert!((f[1] - in_buf[i][1]).abs() < 1e-6);
    }

    // OFF: bypasses input (ADR 0104, ADR 0140)
    cfg.graph.as_mut().unwrap().node_groups[0].bypass = false;
    cfg.graph.as_mut().unwrap().node_groups[0].enabled = false;
    let mut compiled_off = CompiledAudioGraph::compile(&cfg, 64).expect("compile off");
    out_buf.fill([1.0, 1.0]);
    {
        let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
        compiled_off.process_block(&inputs, &mut outputs, 64);
    }
    for (i, f) in out_buf.iter().enumerate() {
        assert!((f[0] - in_buf[i][0]).abs() < 1e-6);
        assert!((f[1] - in_buf[i][1]).abs() < 1e-6);
    }
}
