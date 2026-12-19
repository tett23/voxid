use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, ChannelGroup, DuckingTarget, EqBandConfig, EqFilterType, GraphEdgeConfig,
    GraphNodeConfig, GraphNodeKind, GraphPortRef, GroupKind, HowlingProtectionMode,
    InputChannelMode, InputDevice, InputSoloMode, MixerSend, NodeGroupConfig, NodePosition,
    OutputDevice, SendTap, SidechainDuckingConfig, VoxidConfig, WindowBoundsConfig,
};
use voxid::engine::{
    AudioGraph, EngineCommand, EngineCommandQueue, EngineError, EngineReconciler,
    GraphNodeParamKey, ReconcilePlan,
};
use voxid::mixer::{BusId, GroupId, InputId, SendTap as MixerSendTap, SoloMode, StereoFrame};
use voxid::ui_state::WaveformRing;

fn pos(x: f32, y: f32) -> NodePosition {
    NodePosition { x, y }
}

fn node(id: &str, kind: GraphNodeKind, device_id: Option<&str>) -> GraphNodeConfig {
    GraphNodeConfig {
        id: id.to_string(),
        kind,
        label: None,
        device_id: device_id.map(str::to_string),
        enabled: true,
        bypass: false,
        position: pos(0.0, 0.0),
        params: BTreeMap::new(),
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
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.sends.push(MixerSend {
        input_id: "mic".to_string(),
        output_id: "stream".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.groups.push(ChannelGroup {
        id: "dca-1".to_string(),
        name: "DCA 1".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["mic".to_string()],
        enabled: true,
        gain_db: 0.0,
        mute: false,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, Some("mic")),
            node("n-gain", GraphNodeKind::GainPan, None),
            node("n-out", GraphNodeKind::Output, Some("stream")),
        ],
        edges: vec![edge("n-in", "g-1"), edge("g-1", "n-out")],
        node_groups: vec![NodeGroupConfig {
            id: "g-1".to_string(),
            name: "Group 1".to_string(),
            node_ids: vec!["n-gain".to_string()],
            enabled: true,
            bypass: false,
            position: pos(100.0, 50.0),
        }],
    });
    cfg.normalized()
}

#[test]
fn adr0158_i1_a1_noop_on_identical_or_ui_only_config() {
    let committed = base_config();
    assert_eq!(
        EngineReconciler::diff(&committed, &committed).unwrap(),
        ReconcilePlan::NoOp
    );

    let mut desired = committed.clone();
    desired.window_bounds = Some(WindowBoundsConfig {
        x: 100.0,
        y: 200.0,
        width: 1280.0,
        height: 720.0,
        display_uuid: None,
    });
    desired.ui_layout.split_ratio = 0.42;
    desired.groups[0].collapsed = true;
    desired.groups[0].name = "Renamed DCA".to_string();
    if let Some(ref mut g) = desired.graph {
        g.nodes[1].label = Some("Gain Label".to_string());
        g.nodes[1].position = pos(300.0, 400.0);
        g.node_groups[0].name = "Renamed Node Group".to_string();
        g.node_groups[0].position = pos(500.0, 600.0);
    }

    assert_eq!(
        EngineReconciler::diff(&committed, &desired).unwrap(),
        ReconcilePlan::NoOp
    );
}

#[test]
fn adr0158_i2_a1_live_commands_without_swap_on_param_and_group_toggles() {
    let committed = base_config();
    let mut desired = committed.clone();

    desired.howling_guard.mode = HowlingProtectionMode::AutoDisable;
    desired.inputs[0].gain_db = -3.5;
    desired.inputs[0].pan = 0.25;
    desired.outputs[0].gain_db = -2.0;
    desired.groups[0].gain_db = -1.5;

    let sorted_ids = desired
        .graph
        .as_ref()
        .unwrap()
        .sorted_node_ids(&desired.inputs, &desired.outputs)
        .unwrap();
    let gain_node_idx = sorted_ids.iter().position(|id| id == "n-gain").unwrap();

    if let Some(ref mut g) = desired.graph
        && let Some(gain_node) = g.nodes.iter_mut().find(|n| n.id == "n-gain")
    {
        gain_node.enabled = false;
        gain_node.bypass = true;
        gain_node
            .params
            .insert("gain_db".to_string(), toml::Value::Float(-6.0));
    }
    if let Some(ref mut g) = desired.graph {
        g.node_groups[0].enabled = false;
        g.node_groups[0].bypass = true;
    }

    let plan = EngineReconciler::diff(&committed, &desired).unwrap();
    let ReconcilePlan::LiveCommands {
        commands,
        output_driver_toggles,
        input_driver_toggles,
    } = plan
    else {
        panic!("expected LiveCommands, got {plan:?}");
    };

    assert!(output_driver_toggles.is_empty());
    assert!(input_driver_toggles.is_empty());
    assert!(commands.iter().all(|c| !matches!(
        c,
        EngineCommand::SwapCompiledGraph(_) | EngineCommand::ClearCompiledGraph
    )));

    assert!(commands.contains(&EngineCommand::SetHowlingProtectionMode(
        HowlingProtectionMode::AutoDisable
    )));
    assert!(commands.contains(&EngineCommand::SetInputGainDb {
        id: InputId(0),
        gain_db: -3.5,
    }));
    assert!(commands.contains(&EngineCommand::SetInputPan {
        id: InputId(0),
        pan: 25.0,
    }));
    assert!(commands.contains(&EngineCommand::SetBusGainDb {
        id: BusId(0),
        gain_db: -2.0,
    }));
    assert!(commands.contains(&EngineCommand::SetGroupGainDb {
        id: GroupId(0),
        gain_db: -1.5,
    }));
    assert!(commands.contains(&EngineCommand::SetGraphNodeEnabled {
        node_index: gain_node_idx,
        enabled: false,
    }));
    assert!(commands.contains(&EngineCommand::SetGraphNodeBypass {
        node_index: gain_node_idx,
        bypass: true,
    }));
    assert!(commands.contains(&EngineCommand::SetGraphNodeGainPan {
        node_index: gain_node_idx,
        gain_db: -6.0,
        pan: 0.0,
    }));
    assert!(commands.contains(&EngineCommand::SetNodeGroupEnabled {
        group_index: 0,
        enabled: false,
    }));
    assert!(commands.contains(&EngineCommand::SetNodeGroupBypass {
        group_index: 0,
        bypass: true,
    }));
}

#[test]
fn adr0158_i2_a1_structural_classification_for_topology_and_audio_format() {
    let committed = base_config();

    // Sample rate change -> Structural { requires_stream_rebuild: true }
    let mut sr_cfg = committed.clone();
    sr_cfg.audio.sample_rate = 44_100;
    assert_eq!(
        EngineReconciler::diff(&committed, &sr_cfg).unwrap(),
        ReconcilePlan::Structural {
            requires_stream_rebuild: true,
            output_driver_toggles: Vec::new(),
            input_driver_toggles: Vec::new(),
        }
    );

    // Graph topology change (add node + edge) -> Structural { requires_stream_rebuild: false }
    let mut topo_cfg = committed.clone();
    if let Some(ref mut g) = topo_cfg.graph {
        g.nodes.push(node("n-lim", GraphNodeKind::Limiter, None));
        g.edges[1] = edge("g-1", "n-lim");
        g.edges.push(edge("n-lim", "n-out"));
    }
    assert_eq!(
        EngineReconciler::diff(&committed, &topo_cfg).unwrap(),
        ReconcilePlan::Structural {
            requires_stream_rebuild: false,
            output_driver_toggles: Vec::new(),
            input_driver_toggles: Vec::new(),
        }
    );

    // Enabling a previously disabled send -> Structural { requires_stream_rebuild: false }
    let mut disabled_send_cfg = committed.clone();
    disabled_send_cfg.sends[0].enabled = false;
    let mut reenabled_send_cfg = disabled_send_cfg.clone();
    reenabled_send_cfg.sends[0].enabled = true;
    assert_eq!(
        EngineReconciler::diff(&disabled_send_cfg, &reenabled_send_cfg).unwrap(),
        ReconcilePlan::Structural {
            requires_stream_rebuild: false,
            output_driver_toggles: Vec::new(),
            input_driver_toggles: Vec::new(),
        }
    );
}

#[test]
fn adr0158_i3_a2_output_and_input_enable_diff_emits_driver_toggle() {
    let committed = base_config();
    let mut desired = committed.clone();
    desired.outputs[0].enabled = false;
    desired.inputs[0].enabled = false;

    let plan = EngineReconciler::diff(&committed, &desired).unwrap();
    let ReconcilePlan::LiveCommands {
        commands,
        output_driver_toggles,
        input_driver_toggles,
    } = plan
    else {
        panic!("expected LiveCommands, got {plan:?}");
    };

    assert_eq!(output_driver_toggles, vec![(0, false)]);
    assert_eq!(input_driver_toggles, vec![(0, false)]);
    assert!(commands.contains(&EngineCommand::SetBusMute {
        id: BusId(0),
        muted: true,
    }));
    assert!(commands.contains(&EngineCommand::SetInputEnabled {
        id: InputId(0),
        enabled: false,
    }));

    // Toggling only the graph Output node's `enabled` must also emit `output_driver_toggles`.
    let mut node_only_desired = committed.clone();
    node_only_desired.graph.as_mut().unwrap().nodes[2].enabled = false;
    let plan2 = EngineReconciler::diff(&committed, &node_only_desired).unwrap();
    let ReconcilePlan::LiveCommands {
        output_driver_toggles: out_toggles_2,
        ..
    } = plan2
    else {
        panic!("expected LiveCommands, got {plan2:?}");
    };
    assert_eq!(out_toggles_2, vec![(0, false)]);
}

#[test]
fn adr0158_prop_live_diff_matches_structural_rebuild_audio_output() {
    let c0 = base_config();

    let mut c1 = c0.clone();
    c1.inputs[0].gain_db = -3.0;
    c1.inputs[0].pan = 0.2;

    let mut c2 = c1.clone();
    c2.outputs[0].gain_db = -2.5;
    c2.groups[0].gain_db = -1.5;

    let mut c3 = c2.clone();
    if let Some(ref mut g) = c3.graph
        && let Some(gain_node) = g.nodes.iter_mut().find(|n| n.id == "n-gain")
    {
        gain_node
            .params
            .insert("gain_db".to_string(), toml::Value::Float(-4.0));
        gain_node
            .params
            .insert("pan".to_string(), toml::Value::Float(-0.25));
    }

    let mut c4 = c3.clone();
    c4.sends[0].level_db = -1.0;

    let steps = [&c0, &c1, &c2, &c3, &c4];

    let (mut live_tx, live_rx) = EngineCommandQueue::new(128);
    let (live_wf_tx, _) = WaveformRing::new(1024);
    let mut live_graph = AudioGraph::from_config(&c0, live_rx, live_wf_tx).unwrap();

    for win in steps.windows(2) {
        let plan = EngineReconciler::diff(win[0], win[1]).unwrap();
        let ReconcilePlan::LiveCommands { commands, .. } = plan else {
            panic!("expected LiveCommands, got {plan:?}");
        };
        for cmd in commands {
            live_tx.push(cmd).unwrap();
        }
    }

    let (_, fresh_rx) = EngineCommandQueue::new(32);
    let (fresh_wf_tx, _) = WaveformRing::new(1024);
    let mut fresh_graph = AudioGraph::from_config(&c4, fresh_rx, fresh_wf_tx).unwrap();

    let in_buf: Vec<StereoFrame> = (0..128)
        .map(|i| {
            let s = ((i as f32) * 0.13).sin() * 0.4;
            [s, s * 0.8]
        })
        .collect();
    let inputs: [&[StereoFrame]; 1] = [&in_buf];
    let mut live_out: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut fresh_out: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut live_mon: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut fresh_mon: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];

    // Settle parameter smoothing ramps.
    for _ in 0..40 {
        let mut live_outs: [&mut [StereoFrame]; 1] = [&mut live_out];
        live_graph.process_block(&inputs, &mut live_outs, &mut live_mon, 128);
        let mut fresh_outs: [&mut [StereoFrame]; 1] = [&mut fresh_out];
        fresh_graph.process_block(&inputs, &mut fresh_outs, &mut fresh_mon, 128);
    }

    for (i, (l, f)) in live_out.iter().zip(fresh_out.iter()).enumerate() {
        assert!(
            (l[0] - f[0]).abs() < 1e-4 && (l[1] - f[1]).abs() < 1e-4,
            "sample {i} mismatch: live={l:?}, fresh={f:?}"
        );
    }
}

#[test]
fn adr0158_diff_covers_sends_ducking_eq_bgm_inputs_outputs_groups_and_nodes() {
    let mut committed = base_config();
    committed.ducking.push(SidechainDuckingConfig {
        id: "duck-1".to_string(),
        enabled: true,
        trigger_source_id: "mic".to_string(),
        target_id: DuckingTarget::OutputBus("stream".to_string()),
        threshold_db: -30.0,
        range_db: -12.0,
        ratio: 4.0,
        attack_ms: 5.0,
        hold_ms: 50.0,
        release_ms: 100.0,
    });
    if let Some(ref mut g) = committed.graph {
        g.nodes.push(node("n-delay", GraphNodeKind::Delay, None));
        g.nodes.push(node("n-eq", GraphNodeKind::Equalizer, None));
        g.nodes
            .push(node("n-bin", GraphNodeKind::BinauralPanner, None));
        g.edges[1] = edge("g-1", "n-delay");
        g.edges.push(edge("n-delay", "n-eq"));
        g.edges.push(edge("n-eq", "n-bin"));
        g.edges.push(edge("n-bin", "n-out"));
    }
    let committed = committed.normalized();

    let mut desired = committed.clone();

    // Sends
    desired.sends[0].level_db = -4.5;
    desired.sends[0].tap = SendTap::PreFader;
    desired.sends[0].enabled = false;

    // Ducking (toggle enabled only -> SetDuckingRuleEnabled)
    desired.ducking[0].enabled = false;

    // Master EQ
    desired.master_eq.bypass = true;
    desired.master_eq.bands.push(EqBandConfig {
        enabled: true,
        filter_type: EqFilterType::Peaking,
        freq_hz: 1000.0,
        gain_db: 3.0,
        q: 1.4,
        ..EqBandConfig::default()
    });

    // BGM fade
    desired.bgm_deck.fade_seconds = 2.5;

    // Inputs: mute, solo, phase_invert, delay_ms, bypass, channel_mode, eq
    desired.inputs[0].mute = true;
    desired.inputs[0].solo = InputSoloMode::Pfl;
    desired.inputs[0].phase_invert = true;
    desired.inputs[0].delay_ms = 12.5;
    desired.inputs[0].bypass = true;
    desired.inputs[0].channel_mode = InputChannelMode::MonoL;
    desired.inputs[0].eq.bypass = true;

    // Outputs: mute, monitor, eq
    desired.outputs[0].mute = true;
    desired.outputs[0].monitor = true;
    desired.outputs[0].eq.bypass = true;

    // Groups: enabled, mute, solo, monitor
    desired.groups[0].enabled = false;
    desired.groups[0].mute = true;
    desired.groups[0].solo = true;
    desired.groups[0].monitor = true;

    // Graph nodes: Delay, Equalizer, BinauralPanner
    let sorted_ids = desired
        .graph
        .as_ref()
        .unwrap()
        .sorted_node_ids(&desired.inputs, &desired.outputs)
        .unwrap();
    let delay_idx = sorted_ids.iter().position(|id| id == "n-delay").unwrap();
    let eq_idx = sorted_ids.iter().position(|id| id == "n-eq").unwrap();
    let bin_idx = sorted_ids.iter().position(|id| id == "n-bin").unwrap();

    if let Some(ref mut g) = desired.graph {
        for n in &mut g.nodes {
            match n.id.as_str() {
                "n-delay" => {
                    n.params
                        .insert("delay_ms".to_string(), toml::Value::Float(15.0));
                }
                "n-eq" => {
                    n.params
                        .insert("mid_gain_db".to_string(), toml::Value::Float(4.5));
                }
                "n-bin" => {
                    n.params
                        .insert("azimuth_deg".to_string(), toml::Value::Float(30.0));
                }
                _ => {}
            }
        }
    }

    let plan = EngineReconciler::diff(&committed, &desired).unwrap();
    let ReconcilePlan::LiveCommands { commands, .. } = plan else {
        panic!("expected LiveCommands, got {plan:?}");
    };

    assert!(commands.contains(&EngineCommand::SetSend {
        input_id: InputId(0),
        bus_id: BusId(0),
        level_db: -4.5,
        tap: MixerSendTap::PreFader,
        enabled: false,
    }));
    assert!(commands.contains(&EngineCommand::SetDuckingRuleEnabled {
        index: 0,
        enabled: false,
    }));
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, EngineCommand::SetMasterEq { eq } if eq.bypass))
    );
    assert!(commands.contains(&EngineCommand::BgmSetFade { fade_seconds: 2.5 }));
    assert!(commands.contains(&EngineCommand::SetInputMute {
        id: InputId(0),
        muted: true,
    }));
    assert!(commands.contains(&EngineCommand::SetInputSolo {
        id: InputId(0),
        solo: SoloMode::Pfl,
    }));
    assert!(commands.contains(&EngineCommand::SetInputPhaseInvert {
        id: InputId(0),
        phase_invert: true,
    }));
    assert!(commands.contains(&EngineCommand::SetInputDelayMs {
        id: InputId(0),
        delay_ms: 12.5,
    }));
    assert!(commands.contains(&EngineCommand::SetInputBypass {
        id: InputId(0),
        bypass: true,
    }));
    assert!(commands.contains(&EngineCommand::SetInputChannelMode {
        id: InputId(0),
        channel_mode: InputChannelMode::MonoL,
    }));
    assert!(commands.iter().any(|c| matches!(
        c,
        EngineCommand::SetInputEq {
            id: InputId(0),
            eq,
        } if eq.bypass
    )));
    assert!(commands.contains(&EngineCommand::SetBusMute {
        id: BusId(0),
        muted: true,
    }));
    assert!(commands.contains(&EngineCommand::SetBusMonitor {
        id: BusId(0),
        monitor: true,
    }));
    assert!(commands.iter().any(|c| matches!(
        c,
        EngineCommand::SetBusEq {
            id: BusId(0),
            eq,
        } if eq.bypass
    )));
    assert!(commands.contains(&EngineCommand::SetGroupEnabled {
        id: GroupId(0),
        enabled: false,
    }));
    assert!(commands.contains(&EngineCommand::SetGroupMute {
        id: GroupId(0),
        muted: true,
    }));
    assert!(commands.contains(&EngineCommand::SetGroupSolo {
        id: GroupId(0),
        solo: true,
    }));
    assert!(commands.contains(&EngineCommand::SetGroupMonitor {
        id: GroupId(0),
        monitor: true,
    }));
    assert!(commands.contains(&EngineCommand::SetGraphNodeDelayMs {
        node_index: delay_idx,
        delay_ms: 15.0,
    }));
    assert!(commands.contains(&EngineCommand::SetGraphNodeParam {
        node_index: eq_idx,
        key: GraphNodeParamKey::MidGainDb,
        value: 4.5,
    }));
    assert!(commands.contains(&EngineCommand::SetGraphNodeParam {
        node_index: bin_idx,
        key: GraphNodeParamKey::AzimuthDeg,
        value: 30.0,
    }));

    // Ducking threshold change -> SetDuckingRule
    let mut duck_param_desired = committed.clone();
    duck_param_desired.ducking[0].threshold_db = -24.0;
    let duck_plan = EngineReconciler::diff(&committed, &duck_param_desired).unwrap();
    let ReconcilePlan::LiveCommands {
        commands: duck_cmds,
        ..
    } = duck_plan
    else {
        panic!("expected LiveCommands for ducking param change, got {duck_plan:?}");
    };
    assert!(
        duck_cmds
            .iter()
            .any(|c| matches!(c, EngineCommand::SetDuckingRule { index: 0, .. }))
    );

    // Invalid desired -> Err(EngineError::InvalidConfig(_))
    let mut invalid_desired = committed.clone();
    invalid_desired.audio.buffer_frames = 17;
    assert!(matches!(
        EngineReconciler::diff(&committed, &invalid_desired),
        Err(EngineError::InvalidConfig(_))
    ));
}

#[test]
fn adr0158_removed_node_param_triggers_structural_and_endpoint_conflict_errors() {
    let mut committed = base_config();
    if let Some(ref mut g) = committed.graph
        && let Some(gain_node) = g.nodes.iter_mut().find(|n| n.id == "n-gain")
    {
        gain_node
            .params
            .insert("gain_db".to_string(), toml::Value::Float(-6.0));
    }

    // Removing a param key from dn.params must fall back to Structural { requires_stream_rebuild: false }.
    let mut removed_param = committed.clone();
    if let Some(ref mut g) = removed_param.graph
        && let Some(gain_node) = g.nodes.iter_mut().find(|n| n.id == "n-gain")
    {
        gain_node.params.remove("gain_db");
    }
    assert_eq!(
        EngineReconciler::diff(&committed, &removed_param).unwrap(),
        ReconcilePlan::Structural {
            requires_stream_rebuild: false,
            output_driver_toggles: Vec::new(),
            input_driver_toggles: Vec::new(),
        }
    );

    // Conflicting ADR 0109 endpoint enabled state -> Err(EngineError::InvalidConfig(_)).
    let mut conflicting = committed.clone();
    conflicting.inputs[0].enabled = false;
    if let Some(ref mut g) = conflicting.graph
        && let Some(in_node) = g.nodes.iter_mut().find(|n| n.id == "n-in")
    {
        // Both changed? No, in_node stayed true while device changed false; wait:
        // that normalizes! To conflict, have two Input nodes for "mic" change to opposite values,
        // or change device to false and node to true from an opposite committed state.
        in_node.enabled = true;
    }
    // Add a second Input node for "mic" with enabled = true, then change one to false and one to true.
    let mut two_in = base_config();
    if let Some(ref mut g) = two_in.graph {
        g.nodes
            .push(node("n-in-2", GraphNodeKind::Input, Some("mic")));
        g.edges.push(edge("n-in-2", "g-1"));
    }
    let two_in = two_in.normalized();
    let mut two_in_conflict = two_in.clone();
    if let Some(ref mut g) = two_in_conflict.graph {
        g.nodes[1].enabled = false;
    }
    two_in_conflict.inputs[0].enabled = true;
    // Wait: here inputs[0] didn't change, only g.nodes[1] changed -> normalizes!
    // If inputs[0].enabled = false AND g.nodes[1].enabled = true (when committed had g.nodes[1].enabled = false):
    let mut committed_false_node = two_in.clone();
    if let Some(ref mut g) = committed_false_node.graph {
        g.nodes[1].enabled = false;
    }
    let mut conflict_desired = committed_false_node.clone();
    conflict_desired.inputs[0].enabled = false;
    if let Some(ref mut g) = conflict_desired.graph {
        g.nodes[1].enabled = true;
    }
    assert!(matches!(
        EngineReconciler::diff(&committed_false_node, &conflict_desired),
        Err(EngineError::InvalidConfig(_))
    ));
}
