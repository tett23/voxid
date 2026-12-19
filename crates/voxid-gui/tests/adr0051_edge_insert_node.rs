use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    MixerSend, NodePosition, OutputDevice, SendTap, VoxidConfig,
};
use voxid::fs as vfs;
use voxid_gui::bridge::GuiEngineBridge;
use voxid_gui::node_editor::{
    EdgeInsertPlan, INSERTABLE_EDGE_NODE_KINDS, build_graph_with_inserted_node,
    compute_insert_node_on_edge,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0051-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_two_node_graph(enabled: bool) -> (AudioGraphConfig, GraphPortRef, GraphPortRef) {
    let from = GraphPortRef {
        node_id: "in-mic-1".to_string(),
        port: "out".to_string(),
    };
    let to = GraphPortRef {
        node_id: "out-bus-1".to_string(),
        port: "in".to_string(),
    };
    let graph = AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "in-mic-1".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("Mic 1".to_string()),
                device_id: Some("mic-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 100.0, y: 100.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "out-bus-1".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("Stream".to_string()),
                device_id: Some("bus-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 300.0, y: 200.0 },
                params: BTreeMap::new(),
            },
        ],
        edges: vec![GraphEdgeConfig {
            from: from.clone(),
            to: to.clone(),
            enabled,
        }],
        node_groups: Vec::new(),
    };
    (graph, from, to)
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("bus-1", "Stream"));
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "bus-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg
}

fn apply_insert_with_undo(
    bridge: &mut GuiEngineBridge,
    undo_stack: &mut VecDeque<AudioGraphConfig>,
    from: &GraphPortRef,
    to: &GraphPortRef,
    kind: GraphNodeKind,
    seq: u32,
) -> Result<EdgeInsertPlan, String> {
    let current = bridge
        .config()
        .graph
        .as_ref()
        .ok_or_else(|| "graph not initialized".to_string())?;
    let plan = compute_insert_node_on_edge(current, from, to, kind, seq)?;
    bridge
        .set_graph(plan.next_graph.clone())
        .map_err(|e| e.to_string())?;
    undo_stack.push_back(plan.prev_graph.clone());
    Ok(plan)
}

#[test]
fn adr0051_i1_insert_node_replaces_edge_with_snapped_midpoint() {
    let (graph, from, to) = sample_two_node_graph(true);
    let plan = compute_insert_node_on_edge(&graph, &from, &to, GraphNodeKind::Equalizer, 1)
        .expect("insertion should succeed");

    // Original edge must be removed
    assert!(
        !plan
            .next_graph
            .edges
            .iter()
            .any(|e| e.from == from && e.to == to)
    );

    // New node placed at grid-snapped midpoint ((100+300)/2=200 -> 208, (100+200)/2=150 -> 144)
    let inserted = plan
        .next_graph
        .nodes
        .iter()
        .find(|n| n.id == plan.new_node_id)
        .expect("new node should exist");
    assert_eq!(inserted.kind, GraphNodeKind::Equalizer);
    assert_eq!(inserted.position, NodePosition { x: 208.0, y: 144.0 });

    // Two new edges: from -> new.in and new.out -> to
    let new_in = GraphPortRef {
        node_id: plan.new_node_id.clone(),
        port: "in".to_string(),
    };
    let new_out = GraphPortRef {
        node_id: plan.new_node_id.clone(),
        port: "out".to_string(),
    };
    assert_eq!(plan.next_graph.edges.len(), 2);
    assert!(
        plan.next_graph
            .edges
            .iter()
            .any(|e| e.from == from && e.to == new_in && e.enabled)
    );
    assert!(
        plan.next_graph
            .edges
            .iter()
            .any(|e| e.from == new_out && e.to == to && e.enabled)
    );

    // Menu kind list matches the 10 single-in/single-out intermediate kinds
    assert_eq!(INSERTABLE_EDGE_NODE_KINDS.len(), 11);
    assert!(INSERTABLE_EDGE_NODE_KINDS.contains(&GraphNodeKind::VoiceProfile));
    assert!(INSERTABLE_EDGE_NODE_KINDS.contains(&GraphNodeKind::Reverb));
    assert!(INSERTABLE_EDGE_NODE_KINDS.contains(&GraphNodeKind::VoiceIsolation));
    assert!(!INSERTABLE_EDGE_NODE_KINDS.contains(&GraphNodeKind::Splitter));
    assert!(!INSERTABLE_EDGE_NODE_KINDS.contains(&GraphNodeKind::Mixer));
}

#[test]
fn adr0051_i1_insert_node_preserves_disabled_edge_state() {
    let (graph, from, to) = sample_two_node_graph(false);
    let plan = compute_insert_node_on_edge(&graph, &from, &to, GraphNodeKind::GainPan, 2)
        .expect("insertion on disabled edge should succeed");

    let new_in = GraphPortRef {
        node_id: plan.new_node_id.clone(),
        port: "in".to_string(),
    };
    let new_out = GraphPortRef {
        node_id: plan.new_node_id.clone(),
        port: "out".to_string(),
    };
    let e1 = plan
        .next_graph
        .edges
        .iter()
        .find(|e| e.from == from && e.to == new_in)
        .expect("from -> new.in should exist");
    let e2 = plan
        .next_graph
        .edges
        .iter()
        .find(|e| e.from == new_out && e.to == to)
        .expect("new.out -> to should exist");
    assert!(!e1.enabled);
    assert!(!e2.enabled);
}

#[test]
fn adr0051_i1_i2_insert_on_missing_edge_preserves_graph_and_history() {
    let dir = temp_dir("missing-edge");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    bridge.ensure_graph().unwrap();
    let original_graph = bridge.config().graph.clone().unwrap();
    let mut undo_stack = VecDeque::new();

    let missing_from = GraphPortRef {
        node_id: "in-mic-1".to_string(),
        port: "out".to_string(),
    };
    let missing_to = GraphPortRef {
        node_id: "non-existent".to_string(),
        port: "in".to_string(),
    };

    let err = apply_insert_with_undo(
        &mut bridge,
        &mut undo_stack,
        &missing_from,
        &missing_to,
        GraphNodeKind::Delay,
        1,
    )
    .expect_err("missing edge must fail");
    assert!(!err.is_empty());
    assert_eq!(bridge.config().graph.as_ref(), Some(&original_graph));
    assert!(undo_stack.is_empty());

    // Also verify build_graph_with_inserted_node directly returns Err on missing edge
    let dummy_node = GraphNodeConfig {
        id: "node-delay-99".to_string(),
        kind: GraphNodeKind::Delay,
        label: Some("Delay 99".to_string()),
        device_id: None,
        enabled: true,
        bypass: false,
        position: NodePosition { x: 200.0, y: 150.0 },
        params: BTreeMap::new(),
    };
    assert!(
        build_graph_with_inserted_node(&original_graph, &missing_from, &missing_to, dummy_node)
            .is_err()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn adr0051_i2_insert_node_records_single_undo_step() {
    let dir = temp_dir("undo-step");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    bridge.ensure_graph().unwrap();
    let original_graph = bridge.config().graph.clone().unwrap();
    assert_eq!(original_graph.edges.len(), 1);
    let edge = original_graph.edges[0].clone();

    let mut undo_stack = VecDeque::new();
    let plan = apply_insert_with_undo(
        &mut bridge,
        &mut undo_stack,
        &edge.from,
        &edge.to,
        GraphNodeKind::Compressor,
        1,
    )
    .expect("insertion should succeed");

    assert_eq!(undo_stack.len(), 1);
    assert_eq!(undo_stack.back(), Some(&original_graph));
    let current = bridge.config().graph.as_ref().unwrap();
    assert_eq!(current.edges.len(), 2);
    assert!(current.nodes.iter().any(|n| n.id == plan.new_node_id));

    // Single undo restores original single-edge graph
    let prev = undo_stack.pop_back().unwrap();
    bridge.set_graph(prev).unwrap();
    assert!(undo_stack.is_empty());
    assert_eq!(bridge.config().graph.as_ref(), Some(&original_graph));

    let _ = fs::remove_dir_all(&dir);
}
