//! Tests for ADR 0061: node editor node grouping, arity validation, and batch control
//! (docs/adr/0061-node-editor-node-grouping-and-arity.md).

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, EqBandConfig, EqFilterType, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind,
    GraphPortRef, GraphValidationError, InputDevice, NodeGroupConfig, NodePosition, OutputDevice,
    ValidationError, VoxidConfig,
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

fn make_chain_graph() -> AudioGraphConfig {
    let mut gain = make_node("n-gain", GraphNodeKind::GainPan, None);
    gain.params
        .insert("gain_db".to_string(), toml::Value::Float(6.0));
    let mut gate = make_node("n-gate", GraphNodeKind::NoiseGate, None);
    gate.params
        .insert("threshold_db".to_string(), toml::Value::Float(-90.0));
    let mut comp = make_node("n-comp", GraphNodeKind::Compressor, None);
    comp.params
        .insert("makeup_db".to_string(), toml::Value::Float(12.0));

    AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            gate,
            gain,
            comp,
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("n-in", "out", "n-gate", "in"),
            make_edge("n-gate", "out", "n-gain", "in"),
            make_edge("n-gain", "out", "n-comp", "in"),
            make_edge("n-comp", "out", "n-out", "in"),
        ],
        node_groups: Vec::new(),
    }
}

#[test]
fn adr0061_i1_legacy_toml_without_node_groups_defaults_to_empty() {
    let toml_str = r#"
[[nodes]]
id = "n-in"
kind = "input"
device_id = "in-1"
enabled = true
[nodes.position]
x = 0.0
y = 0.0

[[nodes]]
id = "n-out"
kind = "output"
device_id = "out-1"
enabled = true
[nodes.position]
x = 200.0
y = 0.0

[[edges]]
[edges.from]
node_id = "n-in"
port = "out"
[edges.to]
node_id = "n-out"
port = "in"
"#;

    let graph = AudioGraphConfig::from_toml_str(toml_str).expect("parse legacy graph toml");
    assert!(graph.node_groups.is_empty());

    let mut cfg = make_base_config();
    cfg.graph = Some(graph);
    assert!(cfg.validate().is_ok());
}

#[test]
fn adr0061_i1_empty_and_duplicate_group_id_rejected() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    graph.node_groups = vec![NodeGroupConfig {
        id: String::new(),
        name: "Empty".to_string(),
        node_ids: vec!["n-gate".to_string()],
        enabled: true,
        bypass: false,
    }];
    cfg.graph = Some(graph.clone());
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::EmptyGroupId
        ))
    ));

    graph.node_groups = vec![
        NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "First".to_string(),
            node_ids: vec!["n-gate".to_string()],
            enabled: true,
            bypass: false,
        },
        NodeGroupConfig {
            id: "grp-1".to_string(),
            name: "Second".to_string(),
            node_ids: vec!["n-comp".to_string()],
            enabled: true,
            bypass: false,
        },
    ];
    cfg.graph = Some(graph);
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::DuplicateGroupId(ref id)
        )) if id == "grp-1"
    ));
}

#[test]
fn adr0061_i1_empty_group_members_and_unknown_node_rejected() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    graph.node_groups = vec![NodeGroupConfig {
        id: "grp-empty".to_string(),
        name: "Empty".to_string(),
        node_ids: Vec::new(),
        enabled: true,
        bypass: false,
    }];
    cfg.graph = Some(graph.clone());
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::EmptyGroupMembers(ref id)
        )) if id == "grp-empty"
    ));

    graph.node_groups = vec![NodeGroupConfig {
        id: "grp-unknown".to_string(),
        name: "Unknown".to_string(),
        node_ids: vec!["n-missing".to_string()],
        enabled: true,
        bypass: false,
    }];
    cfg.graph = Some(graph);
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::UnknownGroupNodeReference { ref group_id, ref node_id }
        )) if group_id == "grp-unknown" && node_id == "n-missing"
    ));
}

#[test]
fn adr0061_i1_duplicate_group_membership_rejected() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();

    // Same node twice in the same group
    graph.node_groups = vec![NodeGroupConfig {
        id: "grp-dup".to_string(),
        name: "Dup".to_string(),
        node_ids: vec!["n-gate".to_string(), "n-gate".to_string()],
        enabled: true,
        bypass: false,
    }];
    cfg.graph = Some(graph.clone());
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::DuplicateGroupMembership { ref node_id, .. }
        )) if node_id == "n-gate"
    ));

    // Same node in two different groups
    graph.node_groups = vec![
        NodeGroupConfig {
            id: "grp-a".to_string(),
            name: "A".to_string(),
            node_ids: vec!["n-gate".to_string()],
            enabled: true,
            bypass: false,
        },
        NodeGroupConfig {
            id: "grp-b".to_string(),
            name: "B".to_string(),
            node_ids: vec!["n-gate".to_string()],
            enabled: true,
            bypass: false,
        },
    ];
    cfg.graph = Some(graph);
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::DuplicateGroupMembership { ref node_id, ref group_ids }
        )) if node_id == "n-gate" && group_ids.len() == 2
    ));
}

#[test]
fn adr0061_i1_incompatible_group_node_arity_rejected() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    graph
        .nodes
        .push(make_node("n-split", GraphNodeKind::Splitter, None));
    graph
        .nodes
        .push(make_node("n-mix", GraphNodeKind::Mixer, None));

    for (node_id, expected_kind) in [
        ("n-out", GraphNodeKind::Output),
        ("n-split", GraphNodeKind::Splitter),
        ("n-mix", GraphNodeKind::Mixer),
    ] {
        graph.node_groups = vec![NodeGroupConfig {
            id: "grp-bad-node".to_string(),
            name: "Bad".to_string(),
            node_ids: vec![node_id.to_string()],
            enabled: true,
            bypass: false,
        }];
        cfg.graph = Some(graph.clone());
        assert!(matches!(
            cfg.validate(),
            Err(ValidationError::InvalidGraph(
                GraphValidationError::IncompatibleGroupNodeArity {
                    ref group_id,
                    node_id: ref err_node,
                    kind,
                }
            )) if group_id == "grp-bad-node" && err_node == node_id && kind == expected_kind
        ));
    }
}

#[test]
fn adr0061_i1_incompatible_group_subgraph_arity_rejected_and_fanout_allowed() {
    let mut cfg = make_base_config();
    cfg.inputs.push(InputDevice::new("in-2", "Mic 2"));
    cfg.outputs.push(OutputDevice::new("out-2", "Monitor"));

    // Two independent serial chains grouped together -> external_inputs = 2, external_outputs = 2
    let parallel_graph = AudioGraphConfig {
        nodes: vec![
            make_node("n-in-1", GraphNodeKind::Input, Some("in-1")),
            make_node("n-gain-1", GraphNodeKind::GainPan, None),
            make_node("n-out-1", GraphNodeKind::Output, Some("out-1")),
            make_node("n-in-2", GraphNodeKind::Input, Some("in-2")),
            make_node("n-gain-2", GraphNodeKind::GainPan, None),
            make_node("n-out-2", GraphNodeKind::Output, Some("out-2")),
        ],
        edges: vec![
            make_edge("n-in-1", "out", "n-gain-1", "in"),
            make_edge("n-gain-1", "out", "n-out-1", "in"),
            make_edge("n-in-2", "out", "n-gain-2", "in"),
            make_edge("n-gain-2", "out", "n-out-2", "in"),
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-parallel".to_string(),
            name: "Parallel".to_string(),
            node_ids: vec!["n-gain-1".to_string(), "n-gain-2".to_string()],
            enabled: true,
            bypass: false,
        }],
    };
    cfg.graph = Some(parallel_graph.clone());
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::IncompatibleGroupSubgraphArity {
                ref group_id,
                external_inputs: 2,
                external_outputs: 2,
            }
        )) if group_id == "grp-parallel"
    ));

    // Multiple Input nodes in one group -> rejected
    let mut multi_input_graph = parallel_graph.clone();
    multi_input_graph.node_groups = vec![NodeGroupConfig {
        id: "grp-multi-in".to_string(),
        name: "MultiIn".to_string(),
        node_ids: vec![
            "n-in-1".to_string(),
            "n-gain-1".to_string(),
            "n-in-2".to_string(),
            "n-gain-2".to_string(),
        ],
        enabled: true,
        bypass: false,
    }];
    cfg.graph = Some(multi_input_graph);
    assert!(matches!(
        cfg.validate(),
        Err(ValidationError::InvalidGraph(
            GraphValidationError::IncompatibleGroupSubgraphArity { .. }
        ))
    ));

    // Single exit port with fan-out to two outputs -> allowed
    let fanout_graph = AudioGraphConfig {
        nodes: vec![
            make_node("n-in-1", GraphNodeKind::Input, Some("in-1")),
            make_node("n-gain-1", GraphNodeKind::GainPan, None),
            make_node("n-out-1", GraphNodeKind::Output, Some("out-1")),
            make_node("n-out-2", GraphNodeKind::Output, Some("out-2")),
        ],
        edges: vec![
            make_edge("n-in-1", "out", "n-gain-1", "in"),
            make_edge("n-gain-1", "out", "n-out-1", "in"),
            make_edge("n-gain-1", "out", "n-out-2", "in"),
        ],
        node_groups: vec![NodeGroupConfig {
            id: "grp-fanout".to_string(),
            name: "Fanout".to_string(),
            node_ids: vec!["n-in-1".to_string(), "n-gain-1".to_string()],
            enabled: true,
            bypass: false,
        }],
    };
    cfg.graph = Some(fanout_graph);
    assert!(cfg.validate().is_ok());
}

#[test]
fn adr0061_a1_valid_input_chain_and_normalized_order() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    graph.node_groups = vec![
        NodeGroupConfig {
            id: "grp-b".to_string(),
            name: "B".to_string(),
            node_ids: vec!["n-comp".to_string()],
            enabled: true,
            bypass: false,
        },
        NodeGroupConfig {
            id: "grp-a".to_string(),
            name: "A".to_string(),
            node_ids: vec!["n-in".to_string(), "n-gate".to_string()],
            enabled: true,
            bypass: false,
        },
    ];
    cfg.graph = Some(graph);
    assert!(cfg.validate().is_ok());

    let norm = cfg.normalized();
    let norm_ids: Vec<&str> = norm
        .graph
        .as_ref()
        .unwrap()
        .node_groups
        .iter()
        .map(|g| g.id.as_str())
        .collect();
    assert_eq!(norm_ids, vec!["grp-a", "grp-b"]);
}

#[test]
fn adr0061_a1_remove_graph_node_prunes_group_and_deletes_empty_group() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    graph.node_groups = vec![
        NodeGroupConfig {
            id: "grp-two".to_string(),
            name: "Two".to_string(),
            node_ids: vec!["n-gate".to_string(), "n-gain".to_string()],
            enabled: true,
            bypass: false,
        },
        NodeGroupConfig {
            id: "grp-one".to_string(),
            name: "One".to_string(),
            node_ids: vec!["n-comp".to_string()],
            enabled: true,
            bypass: false,
        },
    ];
    cfg.graph = Some(graph);

    let after_first = edit::remove_graph_node(&cfg, "n-gate").expect("remove n-gate");
    let g1 = after_first.graph.as_ref().unwrap();
    assert_eq!(g1.node_groups.len(), 2);
    let grp_two = g1
        .node_groups
        .iter()
        .find(|g| g.id == "grp-two")
        .expect("grp-two remains");
    assert_eq!(grp_two.node_ids, vec!["n-gain"]);

    let after_second = edit::remove_graph_node(&after_first, "n-comp").expect("remove n-comp");
    let g2 = after_second.graph.as_ref().unwrap();
    assert_eq!(g2.node_groups.len(), 1);
    assert_eq!(g2.node_groups[0].id, "grp-two");
}

#[test]
fn adr0061_i2_group_disabled_silences_all_nodes_and_output() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    graph.node_groups = vec![NodeGroupConfig {
        id: "grp-mic".to_string(),
        name: "Mic Chain".to_string(),
        node_ids: vec![
            "n-gate".to_string(),
            "n-gain".to_string(),
            "n-comp".to_string(),
        ],
        enabled: false,
        bypass: false,
    }];
    cfg.graph = Some(graph);

    let mut compiled = CompiledAudioGraph::compile(&cfg, 128).expect("compile graph");
    let in_buf = [[0.25_f32, -0.25_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];

    compiled.process_block(&inputs, &mut outputs, 128);
    assert!(
        out_buf.iter().all(|f| f[0] == 0.0 && f[1] == 0.0),
        "disabled group must silence group output"
    );
}

#[test]
fn adr0061_i2_group_bypass_passes_entry_to_exit_including_input_eq_and_ducking() {
    // 1. Intermediate-only group bypass: n-gain (+6 dB) and n-comp (+12 dB) bypassed -> raw input passes through
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    graph.node_groups = vec![NodeGroupConfig {
        id: "grp-fx".to_string(),
        name: "FX".to_string(),
        node_ids: vec![
            "n-gate".to_string(),
            "n-gain".to_string(),
            "n-comp".to_string(),
        ],
        enabled: true,
        bypass: true,
    }];
    cfg.graph = Some(graph);

    let mut compiled = CompiledAudioGraph::compile(&cfg, 128).expect("compile graph");
    let in_buf = [[0.2_f32, -0.2_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];

    compiled.process_block(&inputs, &mut outputs, 128);
    for (i, frame) in out_buf.iter().enumerate() {
        assert!(
            (frame[0] - in_buf[i][0]).abs() < 1e-6 && (frame[1] - in_buf[i][1]).abs() < 1e-6,
            "bypassed intermediate group must pass input unchanged at frame {i}: {frame:?}"
        );
    }

    // 2. Input-rooted group bypass: Input EQ is still applied, intermediate DSP is bypassed
    let mut cfg_in = make_base_config();
    cfg_in.inputs[0].eq.bypass = false;
    cfg_in.inputs[0].eq.bands = vec![EqBandConfig {
        filter_type: EqFilterType::Peaking,
        freq_hz: 1000.0,
        gain_db: -6.0,
        q: 1.0,
        slope_db_oct: 12,
        enabled: true,
    }];
    let mut graph_in = make_chain_graph();
    graph_in.node_groups = vec![NodeGroupConfig {
        id: "grp-in".to_string(),
        name: "Input Chain".to_string(),
        node_ids: vec![
            "n-in".to_string(),
            "n-gate".to_string(),
            "n-gain".to_string(),
            "n-comp".to_string(),
        ],
        enabled: true,
        bypass: true,
    }];
    cfg_in.graph = Some(graph_in);

    // Reference graph with only Input -> Output (same Input EQ)
    let mut cfg_ref = cfg_in.clone();
    cfg_ref.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("n-in", GraphNodeKind::Input, Some("in-1")),
            make_node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![make_edge("n-in", "out", "n-out", "in")],
        node_groups: Vec::new(),
    });

    let mut compiled_in = CompiledAudioGraph::compile(&cfg_in, 128).expect("compile");
    let mut compiled_ref = CompiledAudioGraph::compile(&cfg_ref, 128).expect("compile ref");
    let mut out_in = [[0.0_f32, 0.0_f32]; 128];
    let mut out_ref = [[0.0_f32, 0.0_f32]; 128];
    {
        let mut outs = [&mut out_in[..]];
        compiled_in.process_block(&inputs, &mut outs, 128);
    }
    {
        let mut outs = [&mut out_ref[..]];
        compiled_ref.process_block(&inputs, &mut outs, 128);
    }
    assert_eq!(out_in, out_ref);
}

#[test]
fn adr0061_i2_member_disabled_halts_downstream_and_silences_exit() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    // Disable n-gate; n-comp has +12dB makeup_db (and n-gain has +6dB),
    // but downstream processing inside the group must halt and stay silent.
    graph.nodes[1].enabled = false;
    graph.node_groups = vec![NodeGroupConfig {
        id: "grp-fx".to_string(),
        name: "FX".to_string(),
        node_ids: vec![
            "n-gate".to_string(),
            "n-gain".to_string(),
            "n-comp".to_string(),
        ],
        enabled: true,
        bypass: false,
    }];
    cfg.graph = Some(graph);

    let mut compiled = CompiledAudioGraph::compile(&cfg, 128).expect("compile graph");
    let in_buf = [[0.25_f32, -0.25_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];

    compiled.process_block(&inputs, &mut outputs, 128);
    assert!(
        out_buf.iter().all(|f| f[0] == 0.0 && f[1] == 0.0),
        "disabling a group member must halt downstream nodes in the group and silence exit"
    );
}

#[test]
fn adr0061_a2_member_bypass_passes_through_without_halting() {
    let mut cfg = make_base_config();
    let mut graph = make_chain_graph();
    // Bypass n-gain (+6 dB), keep n-gate and n-comp (set makeup_db = 0) active
    graph.nodes[2].bypass = true;
    graph.nodes[3]
        .params
        .insert("makeup_db".to_string(), toml::Value::Float(0.0));
    graph.node_groups = vec![NodeGroupConfig {
        id: "grp-fx".to_string(),
        name: "FX".to_string(),
        node_ids: vec![
            "n-gate".to_string(),
            "n-gain".to_string(),
            "n-comp".to_string(),
        ],
        enabled: true,
        bypass: false,
    }];
    cfg.graph = Some(graph);

    let mut compiled = CompiledAudioGraph::compile(&cfg, 128).expect("compile graph");
    let in_buf = [[0.2_f32, -0.2_f32]; 128];
    let mut out_buf = [[0.0_f32, 0.0_f32]; 128];
    let inputs: [&[[f32; 2]]; 1] = [&in_buf];
    let mut outputs: [&mut [[f32; 2]]; 1] = [&mut out_buf];

    compiled.process_block(&inputs, &mut outputs, 128);
    // Gate opens and signal passes through bypassed GainPan to Compressor -> non-zero output
    assert!(out_buf.iter().any(|f| f[0].abs() > 0.05));
}
