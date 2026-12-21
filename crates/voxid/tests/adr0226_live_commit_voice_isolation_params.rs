//! Root ADR 0226: the always-attached GUI sends `VoiceIsolation` preset and toggle edits
//! through `LiveCommit`, so the daemon must store them in the forms that `graph.rs` accepts.

#![cfg(feature = "ipc")]

use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice,
    NodePosition, OutputDevice, VoiceIsolationPreset, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, EngineReconciler, LiveCommitPayload, ReconcilePlan, RuntimeMode,
    apply_live_commit_on_runtime,
};

fn node(
    id: &str,
    kind: GraphNodeKind,
    device_id: Option<&str>,
    params: BTreeMap<String, toml::Value>,
) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(ToString::to_string),
        enabled: true,
        bypass: false,
        position: NodePosition { x: 0.0, y: 0.0 },
        params,
    }
}

fn edge(from: &str, to: &str) -> GraphEdgeConfig {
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

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic"));
    cfg.outputs.push(OutputDevice::new("out-1", "Out"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, Some("in-1"), BTreeMap::new()),
            node(
                "n-vi",
                GraphNodeKind::VoiceIsolation,
                None,
                VoiceIsolationPreset::Standard.to_params_map(10.0),
            ),
            node(
                "n-out",
                GraphNodeKind::Output,
                Some("out-1"),
                BTreeMap::new(),
            ),
        ],
        edges: vec![edge("n-in", "n-vi"), edge("n-vi", "n-out")],
        node_groups: vec![],
    });
    cfg.normalized()
}

fn vi_params(cfg: &VoxidConfig) -> &BTreeMap<String, toml::Value> {
    &cfg.graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.id == "n-vi")
        .unwrap()
        .params
}

fn live_commit(rt: &mut AudioEngineRuntime, desired: &VoxidConfig) {
    let ReconcilePlan::LiveCommands { commands, .. } =
        EngineReconciler::diff(rt.config(), desired).unwrap()
    else {
        panic!("expected a live plan");
    };
    let payload = LiveCommitPayload {
        expected_revision: rt.config_revision(),
        commands,
        input_driver_toggles: vec![],
        output_driver_toggles: vec![],
    };
    apply_live_commit_on_runtime(rt, &payload, None)
        .expect("live commit must validate")
        .expect("revision must match");
}

#[test]
fn adr0226_live_commit_stores_voice_isolation_preset_and_toggles() {
    let cfg = base_config();
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::HeadlessDaemon).unwrap();

    let mut aggressive = cfg.clone();
    aggressive
        .graph
        .as_mut()
        .unwrap()
        .nodes
        .iter_mut()
        .find(|n| n.id == "n-vi")
        .unwrap()
        .params = VoiceIsolationPreset::Aggressive.to_params_map(10.0);
    live_commit(&mut rt, &aggressive);
    assert_eq!(
        vi_params(rt.config()).get("preset"),
        Some(&toml::Value::String("aggressive".to_string()))
    );

    let mut ns_off = rt.config().clone();
    ns_off
        .graph
        .as_mut()
        .unwrap()
        .nodes
        .iter_mut()
        .find(|n| n.id == "n-vi")
        .unwrap()
        .params
        .insert("ns_enabled".to_string(), toml::Value::Boolean(false));
    live_commit(&mut rt, &ns_off);
    assert_eq!(
        vi_params(rt.config()).get("ns_enabled"),
        Some(&toml::Value::Boolean(false))
    );
}
