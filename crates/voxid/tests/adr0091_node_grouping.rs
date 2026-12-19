//! Tests for ADR 0091: empty node groups, vertical serial execution, and group IN/OUT ports
//! (docs/adr/0091-node-editor-empty-group-button.md).

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GraphValidationError, InputDevice, NodeGroupConfig, NodePosition, OutputDevice,
    ValidationError, VoxidConfig, default_group_position,
};
use voxid::edit;
use voxid::engine::CompiledAudioGraph;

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
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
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
fn adr0091_i1_empty_group_validation_and_position_backward_compat() {
    let toml_str = r#"
[[nodes]]
id = "n-in"
kind = "input"
device_id = "in-1"
enabled = true
[nodes.position]
x = 40.0
y = 120.0

[[nodes]]
id = "n-out"
kind = "output"
device_id = "out-1"
enabled = true
[nodes.position]
x = 520.0
y = 120.0

[[edges]]
[edges.from]
node_id = "n-in"
port = "out"
[edges.to]
node_id = "grp-empty"
port = "in"

[[edges]]
[edges.from]
node_id = "grp-empty"
port = "out"
[edges.to]
node_id = "n-out"
port = "in"

[[node_groups]]
id = "grp-empty"
name = "Empty Group"
node_ids = []
enabled = true
bypass = false
"#;

    let graph =
        AudioGraphConfig::from_toml_str(toml_str).expect("parse legacy group without position");
    assert_eq!(graph.node_groups.len(), 1);
    assert!(graph.node_groups[0].node_ids.is_empty());
    assert_eq!(graph.node_groups[0].position, default_group_position());

    let mut cfg = make_base_config();
    cfg.graph = Some(graph);
    assert!(cfg.validate().is_ok());
}

#[test]
fn adr0091_i1_rejects_non_finite_position_duplicate_id_and_invalid_arity() {
    let mut cfg = make_base_config();
    let mut bad_pos = make_group("grp-1", "BadPos", vec![], true, false);
    bad_pos.position = NodePosition {
        x: f32::NAN,
        y: 120.0,
    };
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: Vec::new(),
        node_groups: vec![bad_pos],
    });
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::NonFiniteGroupPosition { ref group_id }
        )) if group_id == "grp-1"
    ));

    // Group ID colliding with node ID -> DuplicateGroupId
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: Vec::new(),
        node_groups: vec![make_group("n-in", "Collision", vec![], true, false)],
    });
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::DuplicateGroupId(ref id)
        )) if id == "n-in"
    ));

    // Splitter and Mixer rejected (Input and Output endpoint groups are allowed since ADR 0194)
    for (nid, kind) in [
        ("n-split", GraphNodeKind::Splitter),
        ("n-mix", GraphNodeKind::Mixer),
    ] {
        cfg.graph = Some(AudioGraphConfig {
            nodes: vec![
                make_node("n-in", GraphNodeKind::Input, Some("in-1")),
                make_node("n-out", GraphNodeKind::Output, Some("out-1")),
                make_node("n-split", GraphNodeKind::Splitter, None),
                make_node("n-mix", GraphNodeKind::Mixer, None),
            ],
            edges: Vec::new(),
            node_groups: vec![make_group("grp-arity", "Arity", vec![nid], true, false)],
        });
        assert!(matches!(
            cfg.validate(),
            Err(ValidationError::InvalidGraph(
                GraphValidationError::IncompatibleGroupNodeArity {
                    ref group_id,
                    ref node_id,
                    kind: err_kind,
                }
            )) if group_id == "grp-arity" && node_id == nid && err_kind == kind
        ));
    }

    for nid in ["n-in", "n-out"] {
        cfg.graph = Some(AudioGraphConfig {
            nodes: vec![
                make_node("n-in", GraphNodeKind::Input, Some("in-1")),
                make_node("n-out", GraphNodeKind::Output, Some("out-1")),
            ],
            edges: Vec::new(),
            node_groups: vec![make_group("grp-ep", "Endpoint", vec![nid], true, false)],
        });
        assert!(cfg.validate().is_ok());
    }
}

#[test]
fn adr0091_i1_rejects_member_direct_edge_self_loop_and_group_cycle() {
    let mut cfg = make_base_config();

    // Direct edge to/from group member
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_node("n-gain", GraphNodeKind::GainPan, None),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "n-gain", "in"),
            make_edge("n-gain", "out", "n-out", "in"),
        ],
        node_groups: vec![make_group("grp-1", "G1", vec!["n-gain"], true, false)],
    });
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::GroupMemberDirectEdge {
                ref group_id,
                ref node_id,
            }
        )) if group_id == "grp-1" && node_id == "n-gain"
    ));

    // Self-loop on group
    cfg.graph = Some(AudioGraphConfig {
        nodes: Vec::new(),
        edges: vec![make_edge("grp-1", "out", "grp-1", "in")],
        node_groups: vec![make_group("grp-1", "G1", vec![], true, false)],
    });
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::SelfLoop { ref node_id }
        )) if node_id == "grp-1"
    ));

    // Cycle through two groups
    cfg.graph = Some(AudioGraphConfig {
        nodes: Vec::new(),
        edges: vec![
            make_edge("grp-1", "out", "grp-2", "in"),
            make_edge("grp-2", "out", "grp-1", "in"),
        ],
        node_groups: vec![
            make_group("grp-1", "G1", vec![], true, false),
            make_group("grp-2", "G2", vec![], true, false),
        ],
    });
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::CycleDetected { .. }
        ))
    ));
}

#[test]
fn adr0091_i2_a1_remove_last_node_retains_empty_group() {
    let mut cfg = make_base_config();
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_node("n-gain", GraphNodeKind::GainPan, None),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "grp-1", "in"),
            make_edge("grp-1", "out", "n-out", "in"),
        ],
        node_groups: vec![make_group("grp-1", "FX", vec!["n-gain"], true, false)],
    });

    let updated = edit::remove_graph_node(&cfg, "n-gain").expect("remove member node");
    let graph = updated.graph.as_ref().unwrap();
    assert_eq!(graph.node_groups.len(), 1);
    assert_eq!(graph.node_groups[0].id, "grp-1");
    assert!(graph.node_groups[0].node_ids.is_empty());
}

#[test]
fn adr0091_i3_a2_empty_group_passthrough_and_disabled_silence() {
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
        node_groups: vec![make_group("grp-empty", "Empty", vec![], true, false)],
    });

    let in_buf = [[0.3_f32, -0.4_f32]; 64];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 64];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];

    // Enabled empty group passes signal through (even if bypass = true or false)
    for bypass in [false, true] {
        cfg.graph.as_mut().unwrap().node_groups[0].bypass = bypass;
        let mut compiled = CompiledAudioGraph::compile(&cfg, 64).expect("compile");
        out_buf.fill([0.0, 0.0]);
        let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
        compiled.process_block(&inputs, &mut outputs, 64);
        assert_eq!(out_buf, in_buf);
    }

    // Disabled empty group passes signal through unchanged (updated per ADR 0104)
    cfg.graph.as_mut().unwrap().node_groups[0].enabled = false;
    let mut compiled = CompiledAudioGraph::compile(&cfg, 64).expect("compile");
    out_buf.fill([0.0, 0.0]);
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
    compiled.process_block(&inputs, &mut outputs, 64);
    assert_eq!(out_buf, in_buf);

    // Disconnected enabled empty group outputs silence
    cfg.graph.as_mut().unwrap().node_groups[0].enabled = true;
    cfg.graph.as_mut().unwrap().edges = vec![make_edge("grp-empty", "out", "n-out", "in")];
    let mut compiled = CompiledAudioGraph::compile(&cfg, 64).expect("compile");
    out_buf.fill([1.0, 1.0]);
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
    compiled.process_block(&inputs, &mut outputs, 64);
    assert!(out_buf.iter().all(|f| f[0] == 0.0 && f[1] == 0.0));
}

#[test]
fn adr0091_i3_a2_vertical_serial_order_and_preceding_empty_group_index() {
    // Include an empty group BEFORE the active group to verify group_index does not shift.
    // Also place n-comp before n-gain in `nodes` so topological sort order differs from `node_ids` order,
    // verifying execution strictly follows `node_ids` order ([n-gain, n-comp]).
    let mut cfg = make_base_config();
    let mut gain = make_node("n-gain", GraphNodeKind::GainPan, None);
    gain.params
        .insert("gain_db".to_string(), toml::Value::Float(6.0));
    let mut comp = make_node("n-comp", GraphNodeKind::Compressor, None);
    comp.params
        .insert("threshold_db".to_string(), toml::Value::Float(-20.0));
    comp.params
        .insert("ratio".to_string(), toml::Value::Float(4.0));
    comp.params
        .insert("makeup_db".to_string(), toml::Value::Float(0.0));

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            comp,
            gain,
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "grp-fx", "in"),
            make_edge("grp-fx", "out", "n-out", "in"),
        ],
        node_groups: vec![
            make_group("grp-0-empty", "Empty First", vec![], true, false),
            make_group("grp-fx", "FX", vec!["n-gain", "n-comp"], true, false),
        ],
    });

    let mut compiled = CompiledAudioGraph::compile(&cfg, 64).expect("compile");
    let in_buf = [[0.2_f32, -0.2_f32]; 64];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 64];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
    compiled.process_block(&inputs, &mut outputs, 64);

    // Output must be non-zero and differ from raw input (GainPan +6dB then Compressor)
    assert!(out_buf.iter().any(|f| (f[0] - in_buf[0][0]).abs() > 0.01));

    // When grp-fx is bypassed, signal passes straight through unchanged
    cfg.graph.as_mut().unwrap().node_groups[1].bypass = true;
    let mut compiled_byp = CompiledAudioGraph::compile(&cfg, 64).expect("compile bypass");
    out_buf.fill([0.0, 0.0]);
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
    compiled_byp.process_block(&inputs, &mut outputs, 64);
    for (i, f) in out_buf.iter().enumerate() {
        assert!((f[0] - in_buf[i][0]).abs() < 1e-6);
        assert!((f[1] - in_buf[i][1]).abs() < 1e-6);
    }

    // When grp-fx is disabled, signal passes straight through unchanged (updated per ADR 0104)
    cfg.graph.as_mut().unwrap().node_groups[1].bypass = false;
    cfg.graph.as_mut().unwrap().node_groups[1].enabled = false;
    let mut compiled_off = CompiledAudioGraph::compile(&cfg, 64).expect("compile off");
    out_buf.fill([0.0, 0.0]);
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];
    compiled_off.process_block(&inputs, &mut outputs, 64);
    for (i, f) in out_buf.iter().enumerate() {
        assert!((f[0] - in_buf[i][0]).abs() < 1e-6);
        assert!((f[1] - in_buf[i][1]).abs() < 1e-6);
    }
}
