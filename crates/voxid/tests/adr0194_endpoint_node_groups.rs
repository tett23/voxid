//! Tests for root ADR 0194: InputEndpoint and OutputEndpoint node groups
//! without `in` or `out` ports.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;

use voxid::chain::{
    ChainApplyMode, ChainApplyOptions, ChainExportOptions, ChainImportError, ChainSlotMapping,
    apply_portable_chain, export_portable_chain, parse_portable_chain,
};
use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GraphValidationError, InputDevice, NodeGroupConfig, NodeGroupKind, NodePosition, OutputDevice,
    PortDirection, VoxidConfig, classify_node_group, default_group_position,
};
use voxid::engine::{CompiledAudioGraph, EngineCommand, EngineReconciler, ReconcilePlan};
use voxid::mixer::StereoFrame;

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

fn base_two_in_two_out_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("in-2", "Mic 2"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.outputs.push(OutputDevice::new("out-2", "Monitor"));
    cfg
}

#[test]
fn adr0194_i1_i2_a1_classifies_endpoint_groups_and_rejects_invalid_ports_and_mixing() {
    let cfg = base_two_in_two_out_config();
    let nodes = [
        make_node("in-1", GraphNodeKind::Input, Some("in-1")),
        make_node("in-2", GraphNodeKind::Input, Some("in-2")),
        make_node("n-gain", GraphNodeKind::GainPan, None),
        make_node("n-split", GraphNodeKind::Splitter, None),
        make_node("n-mix", GraphNodeKind::Mixer, None),
        make_node("out-1", GraphNodeKind::Output, Some("out-1")),
        make_node("out-2", GraphNodeKind::Output, Some("out-2")),
    ];
    let node_map: BTreeMap<&str, &GraphNodeConfig> =
        nodes.iter().map(|n| (n.id.as_str(), n)).collect();

    assert_eq!(
        classify_node_group(
            &make_group("g-empty", "Empty", vec![], true, false),
            &node_map
        ),
        Ok(NodeGroupKind::Empty)
    );
    assert_eq!(
        classify_node_group(
            &make_group("g-ser", "Series", vec!["n-gain"], true, false),
            &node_map
        ),
        Ok(NodeGroupKind::Series)
    );
    assert_eq!(
        classify_node_group(
            &make_group("g-in", "Inputs", vec!["in-1", "in-2"], true, false),
            &node_map
        ),
        Ok(NodeGroupKind::InputEndpoint)
    );
    assert_eq!(
        classify_node_group(
            &make_group("g-out", "Outputs", vec!["out-1", "out-2"], true, false),
            &node_map
        ),
        Ok(NodeGroupKind::OutputEndpoint)
    );

    assert_eq!(NodeGroupKind::Empty.ports(), (&["in"][..], &["out"][..]));
    assert_eq!(NodeGroupKind::Series.ports(), (&["in"][..], &["out"][..]));
    assert_eq!(
        NodeGroupKind::InputEndpoint.ports(),
        (&[][..], &["out"][..])
    );
    assert_eq!(
        NodeGroupKind::OutputEndpoint.ports(),
        (&["in"][..], &[][..])
    );

    // Unknown node reference
    assert!(matches!(
        classify_node_group(
            &make_group("g-miss", "Miss", vec!["no-such-node"], true, false),
            &node_map
        ),
        Err(GraphValidationError::UnknownGroupNodeReference {
            ref group_id,
            ref node_id,
        }) if group_id == "g-miss" && node_id == "no-such-node"
    ));

    // Mixed node kinds
    for (gid, members, offender) in [
        ("g-mix-in-dsp", vec!["in-1", "n-gain"], "n-gain"),
        ("g-mix-in-out", vec!["in-1", "out-1"], "out-1"),
        ("g-mix-dsp-out", vec!["n-gain", "out-1"], "out-1"),
    ] {
        assert!(matches!(
            classify_node_group(&make_group(gid, "Mix", members, true, false), &node_map),
            Err(GraphValidationError::MixedGroupNodeKinds {
                ref group_id,
                ref node_id,
            }) if group_id == gid && node_id == offender
        ));
    }

    // Splitter / Mixer remain rejected with IncompatibleGroupNodeArity
    for (nid, expected_kind) in [
        ("n-split", GraphNodeKind::Splitter),
        ("n-mix", GraphNodeKind::Mixer),
    ] {
        assert!(matches!(
            classify_node_group(
                &make_group("g-bad", "Bad", vec![nid], true, false),
                &node_map
            ),
            Err(GraphValidationError::IncompatibleGroupNodeArity {
                ref group_id,
                ref node_id,
                kind,
            }) if group_id == "g-bad" && node_id == nid && kind == expected_kind
        ));
    }

    // Valid InputEndpoint -> GainPan -> OutputEndpoint graph passes validation
    let valid_graph = AudioGraphConfig {
        nodes: vec![
            make_node("in-1", GraphNodeKind::Input, Some("in-1")),
            make_node("in-2", GraphNodeKind::Input, Some("in-2")),
            make_node("n-gain", GraphNodeKind::GainPan, None),
            make_node("out-1", GraphNodeKind::Output, Some("out-1")),
            make_node("out-2", GraphNodeKind::Output, Some("out-2")),
        ],
        edges: vec![
            make_edge("g-in", "out", "n-gain", "in"),
            make_edge("n-gain", "out", "g-out", "in"),
        ],
        node_groups: vec![
            make_group("g-in", "Inputs", vec!["in-1", "in-2"], true, false),
            make_group("g-out", "Outputs", vec!["out-1", "out-2"], true, false),
        ],
    };
    assert!(
        valid_graph
            .validate_and_sort(&cfg.inputs, &cfg.outputs)
            .is_ok()
    );

    // InputEndpoint rejects to.port == "in" as UnknownPortReference
    let mut bad_in_port = valid_graph.clone();
    bad_in_port
        .edges
        .push(make_edge("n-gain", "out", "g-in", "in"));
    assert!(matches!(
        bad_in_port.validate_and_sort(&cfg.inputs, &cfg.outputs),
        Err(GraphValidationError::UnknownPortReference {
            ref node_id,
            ref port,
        }) if node_id == "g-in" && port == "in"
    ));

    // InputEndpoint rejects to.port == "out" as InvalidPortDirection(expected: Input)
    let mut bad_in_dir = valid_graph.clone();
    bad_in_dir
        .edges
        .push(make_edge("n-gain", "out", "g-in", "out"));
    assert!(matches!(
        bad_in_dir.validate_and_sort(&cfg.inputs, &cfg.outputs),
        Err(GraphValidationError::InvalidPortDirection {
            ref node_id,
            ref port,
            expected: PortDirection::Input,
        }) if node_id == "g-in" && port == "out"
    ));

    // OutputEndpoint rejects from.port == "out" as UnknownPortReference
    let mut bad_out_port = valid_graph.clone();
    bad_out_port
        .edges
        .push(make_edge("g-out", "out", "n-gain", "in"));
    assert!(matches!(
        bad_out_port.validate_and_sort(&cfg.inputs, &cfg.outputs),
        Err(GraphValidationError::UnknownPortReference {
            ref node_id,
            ref port,
        }) if node_id == "g-out" && port == "out"
    ));

    // OutputEndpoint rejects from.port == "in" as InvalidPortDirection(expected: Output)
    let mut bad_out_dir = valid_graph.clone();
    bad_out_dir
        .edges
        .push(make_edge("g-out", "in", "n-gain", "in"));
    assert!(matches!(
        bad_out_dir.validate_and_sort(&cfg.inputs, &cfg.outputs),
        Err(GraphValidationError::InvalidPortDirection {
            ref node_id,
            ref port,
            expected: PortDirection::Output,
        }) if node_id == "g-out" && port == "in"
    ));
}

#[test]
fn adr0194_i3_a1_migration_preserves_adr0194_input_groups_and_exports_slots() {
    let mut cfg = base_two_in_two_out_config();

    // Pure InputEndpoint group without direct member edges must NOT be altered by migration
    let mut graph = AudioGraphConfig {
        nodes: vec![
            make_node("in-1", GraphNodeKind::Input, Some("in-1")),
            make_node("in-2", GraphNodeKind::Input, Some("in-2")),
            make_node("out-1", GraphNodeKind::Output, Some("out-1")),
            make_node("out-2", GraphNodeKind::Output, Some("out-2")),
        ],
        edges: vec![make_edge("g-in", "out", "g-out", "in")],
        node_groups: vec![
            make_group("g-in", "Inputs", vec!["in-1", "in-2"], true, false),
            make_group("g-out", "Outputs", vec!["out-1", "out-2"], true, false),
        ],
    };
    let orig = graph.clone();
    assert!(!graph.migrate_legacy_node_groups());
    assert_eq!(graph, orig);

    // Direct member edge on Input group still migrates (legacy ADR 0061)
    let mut legacy_direct = AudioGraphConfig {
        nodes: vec![
            make_node("in-1", GraphNodeKind::Input, Some("in-1")),
            make_node("out-1", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![make_edge("in-1", "out", "out-1", "in")],
        node_groups: vec![make_group("g-old", "Legacy", vec!["in-1"], true, false)],
    };
    assert!(legacy_direct.migrate_legacy_node_groups());
    assert!(legacy_direct.node_groups[0].node_ids.is_empty());

    // Mixed Input + DSP group still migrates (legacy ADR 0061)
    let mut legacy_mixed = AudioGraphConfig {
        nodes: vec![
            make_node("in-1", GraphNodeKind::Input, Some("in-1")),
            make_node("n-gain", GraphNodeKind::GainPan, None),
            make_node("out-1", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            make_edge("in-1", "out", "g-old", "in"),
            make_edge("g-old", "out", "out-1", "in"),
        ],
        node_groups: vec![make_group(
            "g-old",
            "Legacy Mixed",
            vec!["in-1", "n-gain"],
            true,
            false,
        )],
    };
    assert!(legacy_mixed.migrate_legacy_node_groups());
    assert_eq!(legacy_mixed.node_groups[0].node_ids, vec!["n-gain"]);

    // export_portable_chain expands InputEndpoint -> OutputEndpoint Cartesian product and omits endpoint groups
    cfg.graph = Some(graph.clone());
    let exported = export_portable_chain(
        &cfg,
        &ChainExportOptions {
            name: "Endpoint Group Export".to_string(),
            ..Default::default()
        },
    )
    .expect("export should succeed");
    assert!(exported.node_groups.is_empty());
    assert_eq!(exported.slots.inputs.len(), 2);
    assert_eq!(exported.slots.outputs.len(), 2);
    assert_eq!(exported.edges.len(), 4);

    // validate_portable_chain still rejects abstract slot IDs in node_groups
    let mut bad_preset = exported.clone();
    bad_preset
        .node_groups
        .push(voxid::chain::PortableNodeGroup {
            id: "bad-slot-grp".to_string(),
            name: "Bad".to_string(),
            node_ids: vec![exported.slots.inputs[0].id.clone()],
            enabled: true,
            bypass: false,
            position: default_group_position(),
        });
    assert!(matches!(
        bad_preset.to_toml_string(),
        Err(voxid::chain::ChainExportError::SelfValidationFailed(
            ChainImportError::InvalidTopology { .. }
        ))
    ));
    let bad_toml = toml::to_string(&bad_preset).expect("raw serialize");
    let err = parse_portable_chain(&bad_toml).expect_err("slot id in node_groups must fail");
    assert!(
        matches!(err, ChainImportError::InvalidTopology { .. }),
        "expected InvalidTopology, got {err:?}"
    );

    // InsertIntoCurrent does NOT attach to an existing grouped endpoint node
    let mut target_cfg = base_two_in_two_out_config();
    target_cfg.graph = Some(graph);
    let slot_mapping = ChainSlotMapping {
        inputs: exported
            .slots
            .inputs
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.clone(), format!("in-{}", i + 1)))
            .collect(),
        outputs: exported
            .slots
            .outputs
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.clone(), format!("out-{}", i + 1)))
            .collect(),
    };
    let applied = apply_portable_chain(
        &target_cfg,
        &exported,
        &slot_mapping,
        &ChainApplyOptions {
            mode: ChainApplyMode::InsertIntoCurrent,
            apply_master_eq: false,
            apply_howling_guard: false,
        },
    )
    .expect(
        "InsertIntoCurrent should add fresh ungrouped endpoints instead of reusing grouped ones",
    );
    let applied_graph = applied.graph.expect("graph present");
    assert_eq!(applied_graph.nodes.len(), 8);
    assert!(
        applied_graph
            .validate_and_sort(&applied.inputs, &applied.outputs)
            .is_ok()
    );
}

#[test]
fn adr0194_i4_a2_compiled_endpoint_groups_process_parallel_and_mute_on_off() {
    let mut cfg = base_two_in_two_out_config();
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("in-1", GraphNodeKind::Input, Some("in-1")),
            make_node("in-2", GraphNodeKind::Input, Some("in-2")),
            make_node("n-gain", GraphNodeKind::GainPan, None),
            make_node("out-1", GraphNodeKind::Output, Some("out-1")),
            make_node("out-2", GraphNodeKind::Output, Some("out-2")),
        ],
        edges: vec![
            make_edge("g-in", "out", "n-gain", "in"),
            make_edge("n-gain", "out", "g-out", "in"),
        ],
        node_groups: vec![
            make_group("g-in", "Inputs", vec!["in-1", "in-2"], true, false),
            make_group("g-out", "Outputs", vec!["out-1", "out-2"], true, false),
        ],
    });
    let cfg = cfg.normalized();

    let mut compiled = CompiledAudioGraph::compile(&cfg, 64).expect("compile");
    compiled.set_ramp_samples(0);

    let in1 = vec![[0.25_f32, -0.25_f32]; 64];
    let in2 = vec![[0.5_f32, 0.75_f32]; 64];
    let mut out1 = vec![[0.0_f32, 0.0_f32]; 64];
    let mut out2 = vec![[0.0_f32, 0.0_f32]; 64];

    // Both groups ON: parallel sum of inputs fanned out identically to both outputs
    {
        let mut outs: [&mut [StereoFrame]; 2] = [&mut out1, &mut out2];
        compiled.process_block(&[&in1, &in2], &mut outs, 64);
    }
    for i in 0..64 {
        assert!((out1[i][0] - 0.75).abs() < 1e-5);
        assert!((out1[i][1] - 0.5).abs() < 1e-5);
        assert!((out2[i][0] - 0.75).abs() < 1e-5);
        assert!((out2[i][1] - 0.5).abs() < 1e-5);
    }

    // Individual Input member OFF mutes only that member
    let in1_idx = compiled.node_index("in-1").expect("in-1 idx");
    compiled.set_node_enabled(in1_idx, false);
    out1.fill([0.0, 0.0]);
    out2.fill([0.0, 0.0]);
    {
        let mut outs: [&mut [StereoFrame]; 2] = [&mut out1, &mut out2];
        compiled.process_block(&[&in1, &in2], &mut outs, 64);
    }
    for i in 0..64 {
        assert!((out1[i][0] - 0.5).abs() < 1e-5);
        assert!((out1[i][1] - 0.75).abs() < 1e-5);
        assert!((out2[i][0] - 0.5).abs() < 1e-5);
        assert!((out2[i][1] - 0.75).abs() < 1e-5);
    }
    compiled.set_node_enabled(in1_idx, true);

    // Group bypass on InputEndpoint is ignored (does NOT mute or alter output)
    compiled.set_node_group_bypass(0, true);
    out1.fill([0.0, 0.0]);
    out2.fill([0.0, 0.0]);
    {
        let mut outs: [&mut [StereoFrame]; 2] = [&mut out1, &mut out2];
        compiled.process_block(&[&in1, &in2], &mut outs, 64);
    }
    for i in 0..64 {
        assert!((out1[i][0] - 0.75).abs() < 1e-5);
        assert!((out2[i][0] - 0.75).abs() < 1e-5);
    }

    // InputEndpoint OFF mutes output completely
    compiled.set_node_group_enabled(0, false);
    out1.fill([0.0, 0.0]);
    out2.fill([0.0, 0.0]);
    {
        let mut outs: [&mut [StereoFrame]; 2] = [&mut out1, &mut out2];
        compiled.process_block(&[&in1, &in2], &mut outs, 64);
    }
    for i in 0..64 {
        assert_eq!(out1[i], [0.0, 0.0]);
        assert_eq!(out2[i], [0.0, 0.0]);
    }

    // Re-enable InputEndpoint, disable OutputEndpoint -> muted completely
    compiled.set_node_group_enabled(0, true);
    compiled.set_node_group_enabled(1, false);
    out1.fill([0.0, 0.0]);
    out2.fill([0.0, 0.0]);
    {
        let mut outs: [&mut [StereoFrame]; 2] = [&mut out1, &mut out2];
        compiled.process_block(&[&in1, &in2], &mut outs, 64);
    }
    for i in 0..64 {
        assert_eq!(out1[i], [0.0, 0.0]);
        assert_eq!(out2[i], [0.0, 0.0]);
    }
}

#[test]
fn adr0194_i5_a2_reconciler_emits_live_commands_for_endpoint_group_toggle() {
    let mut cfg = base_two_in_two_out_config();
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            make_node("in-1", GraphNodeKind::Input, Some("in-1")),
            make_node("in-2", GraphNodeKind::Input, Some("in-2")),
            make_node("out-1", GraphNodeKind::Output, Some("out-1")),
            make_node("out-2", GraphNodeKind::Output, Some("out-2")),
        ],
        edges: vec![make_edge("g-in", "out", "g-out", "in")],
        node_groups: vec![
            make_group("g-in", "Inputs", vec!["in-1", "in-2"], true, false),
            make_group("g-out", "Outputs", vec!["out-1", "out-2"], true, false),
        ],
    });
    let committed = cfg.normalized();
    let mut desired = committed.clone();
    desired.graph.as_mut().unwrap().node_groups[0].enabled = false;

    let plan = EngineReconciler::diff(&committed, &desired).expect("diff should succeed");
    match plan {
        ReconcilePlan::LiveCommands {
            commands,
            input_driver_toggles,
            output_driver_toggles,
        } => {
            assert_eq!(
                commands,
                vec![EngineCommand::SetNodeGroupEnabled {
                    group_index: 0,
                    enabled: false,
                }]
            );
            assert!(input_driver_toggles.is_empty());
            assert!(output_driver_toggles.is_empty());
        }
        other => panic!("expected LiveCommands, got {other:?}"),
    }
    // Individual input device enabled flags remain untouched
    assert!(desired.inputs.iter().all(|d| d.enabled));
    assert!(desired.outputs.iter().all(|d| d.enabled));
}
