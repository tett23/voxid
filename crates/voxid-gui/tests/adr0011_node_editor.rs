use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use voxid::config::{
    GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice, MixerSend,
    NodePosition, OutputDevice, SendTap, VoxidConfig,
};
use voxid::fs as vfs;
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0011-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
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

#[test]
fn adr0011_a1_a2_a3_a4_a5_gui_bridge_node_editor_workflow() {
    let dir = temp_dir("workflow");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    vfs::save_config(&cfg_path, &sample_config()).unwrap();

    let mut bridge = GuiEngineBridge::startup_for_test(cfg_path.clone(), rt_dir.clone()).unwrap();

    // 1. Add a GainPan intermediate node (auto-converts legacy sends to graph if None)
    let mut params = BTreeMap::new();
    params.insert("gain_db".to_string(), toml::Value::Float(-6.0));
    let gain_node = GraphNodeConfig {
        id: "node-gain".to_string(),
        kind: GraphNodeKind::GainPan,
        label: Some("Gain".to_string()),
        device_id: None,
        enabled: true,
        bypass: false,
        position: NodePosition { x: 280.0, y: 120.0 },
        params,
    };
    bridge.add_graph_node(gain_node).unwrap();

    // 2. Connect in-mic-1 -> node-gain -> out-bus-1
    bridge
        .add_graph_edge(GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "in-mic-1".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "node-gain".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        })
        .unwrap();
    bridge
        .add_graph_edge(GraphEdgeConfig {
            from: GraphPortRef {
                node_id: "node-gain".to_string(),
                port: "out".to_string(),
            },
            to: GraphPortRef {
                node_id: "out-bus-1".to_string(),
                port: "in".to_string(),
            },
            enabled: true,
        })
        .unwrap();

    // 3. Move node position (marks dirty for debounced save, does not fail)
    bridge
        .move_graph_node("node-gain", NodePosition { x: 320.0, y: 180.0 })
        .unwrap();

    // 4. Update node parameter (bypass + gain_db)
    bridge.set_graph_node_bypass("node-gain", true).unwrap();
    bridge
        .set_graph_node_param("node-gain", "gain_db", toml::Value::Float(-3.0))
        .unwrap();

    // 5. Reject invalid edge (self-loop) and preserve config + disk
    let before_cfg = bridge.config().clone();
    bridge.flush_pending_save().unwrap();
    let before_disk = fs::read_to_string(&cfg_path).unwrap();

    let err = bridge.add_graph_edge(GraphEdgeConfig {
        from: GraphPortRef {
            node_id: "node-gain".to_string(),
            port: "out".to_string(),
        },
        to: GraphPortRef {
            node_id: "node-gain".to_string(),
            port: "in".to_string(),
        },
        enabled: true,
    });
    assert!(err.is_err());
    assert_eq!(bridge.config(), &before_cfg);
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before_disk);

    // 6. Shutdown and reload from config.toml -> identical graph state
    bridge.shutdown().unwrap();

    let reloaded = GuiEngineBridge::startup_for_test(cfg_path, rt_dir).unwrap();
    let g = reloaded.config().graph.as_ref().expect("graph persisted");
    let moved = g.nodes.iter().find(|n| n.id == "node-gain").unwrap();
    assert_eq!(moved.position, NodePosition { x: 320.0, y: 180.0 });
    assert!(moved.bypass);
    assert_eq!(moved.params.get("gain_db"), Some(&toml::Value::Float(-3.0)));
}
