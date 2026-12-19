use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, ChannelGroup, DuckingTarget, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind,
    GraphPortRef, GroupKind, InputDevice, MixerSend, NodeGroupConfig, NodePosition, OutputDevice,
    SendTap, SidechainDuckingConfig, VoxidConfig,
};
use voxid::engine::{
    AudioEngineRuntime, AudioGraph, CompiledAudioGraph, EngineCommand, GraphNodeParamKey,
    RuntimeMode, config_to_snapshot,
};
use voxid::mixer::{BusId, GroupId, StereoFrame};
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

fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

#[test]
fn adr0155_i1_a1_sorted_node_ids_excludes_groups_and_matches_compiled_nodes() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, Some("in-1")),
            node("n-gain", GraphNodeKind::GainPan, None),
            node("n-lim", GraphNodeKind::Limiter, None),
            node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![
            edge("n-in", "g-a"),
            edge("g-a", "n-lim"),
            edge("n-lim", "n-out"),
        ],
        node_groups: vec![NodeGroupConfig {
            id: "g-a".to_string(),
            name: "Group A".to_string(),
            node_ids: vec!["n-gain".to_string()],
            enabled: true,
            bypass: false,
            position: pos(100.0, 100.0),
        }],
    });
    let cfg = cfg.normalized();
    let graph_cfg = cfg.graph.as_ref().unwrap();

    // `sorted_node_ids` must exclude `g-a` and match `CompiledAudioGraph::compile` node order.
    let sorted_ids = graph_cfg
        .sorted_node_ids(&cfg.inputs, &cfg.outputs)
        .expect("sorted_node_ids should succeed");
    assert_eq!(sorted_ids, vec!["n-gain", "n-in", "n-lim", "n-out"]);

    let compiled = CompiledAudioGraph::compile(&cfg, 128).expect("compile");
    for (idx, id) in sorted_ids.iter().enumerate() {
        assert_eq!(compiled.node_index(id), Some(idx));
    }
    assert_eq!(compiled.node_index("g-a"), None);

    let rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::EmbeddedInGui).expect("rt");
    assert_eq!(rt.graph_node_index("n-gain"), Some(0));
    assert_eq!(rt.graph_node_index("n-in"), Some(1));
    assert_eq!(rt.graph_node_index("n-lim"), Some(2));
    assert_eq!(rt.graph_node_index("n-out"), Some(3));

    // Verify SetGraphNodeEnabled / SetGraphNodeParam hit exact nodes in AudioGraph.
    let (mut cmd_tx, cmd_rx) = voxid::engine::EngineCommandQueue::new(32);
    let (wf_tx, _) = WaveformRing::new(1024);
    let mut ag = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("AudioGraph");

    let in_buf: Vec<StereoFrame> = vec![[0.5, 0.5]; 128];
    let inputs: [&[StereoFrame]; 1] = [&in_buf];
    let mut out_buf: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut monitor: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];

    // Settle initial ramp.
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    let baseline = out_buf[127][0];
    assert!(baseline > 0.1, "expected non-zero baseline, got {baseline}");

    // Disable `n-out` (index 3); previously index 3 pointed to `n-lim` or out-of-bounds!
    cmd_tx
        .push(EngineCommand::SetGraphNodeEnabled {
            node_index: 3,
            enabled: false,
        })
        .unwrap();
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    assert!(
        out_buf[127][0].abs() < 1e-5,
        "disabling n-out at index 3 must silence output, got {}",
        out_buf[127][0]
    );

    // Re-enable `n-out` (index 3) and set `n-gain` (index 0) to -6 dB.
    cmd_tx
        .push(EngineCommand::SetGraphNodeEnabled {
            node_index: 3,
            enabled: true,
        })
        .unwrap();
    cmd_tx
        .push(EngineCommand::SetGraphNodeParam {
            node_index: 0,
            key: GraphNodeParamKey::GainDb,
            value: -6.0,
        })
        .unwrap();
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    let expected = baseline * db_to_linear(-6.0);
    assert!(
        (out_buf[127][0] - expected).abs() < 1e-2,
        "expected {expected}, got {}",
        out_buf[127][0]
    );

    // Verify SetGraphNodeGainPan and SetGraphNodeBypass on nodes in/after node_groups.
    cmd_tx
        .push(EngineCommand::SetGraphNodeGainPan {
            node_index: 0,
            gain_db: -3.0,
            pan: 0.0,
        })
        .unwrap();
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    let expected_gp = baseline * db_to_linear(-3.0);
    assert!(
        (out_buf[127][0] - expected_gp).abs() < 1e-2,
        "SetGraphNodeGainPan expected {expected_gp}, got {}",
        out_buf[127][0]
    );

    cmd_tx
        .push(EngineCommand::SetGraphNodeBypass {
            node_index: 0,
            bypass: true,
        })
        .unwrap();
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    // Bypassing `n-gain` skips both its -3 dB gain and its -3 dB center pan law.
    let expected_bypassed_gain = baseline / std::f32::consts::FRAC_1_SQRT_2;
    assert!(
        (out_buf[127][0] - expected_bypassed_gain).abs() < 1e-2,
        "SetGraphNodeBypass(true) on n-gain expected {expected_bypassed_gain}, got {}",
        out_buf[127][0]
    );

    // Also verify SetGraphNodeBypass on node after node_groups (`n-lim` at index 2).
    cmd_tx
        .push(EngineCommand::SetGraphNodeBypass {
            node_index: 2,
            bypass: true,
        })
        .unwrap();
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out_buf];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    assert!(
        (out_buf[127][0] - expected_bypassed_gain).abs() < 1e-2,
        "SetGraphNodeBypass(true) on n-lim expected {expected_bypassed_gain}, got {}",
        out_buf[127][0]
    );
}

#[test]
fn adr0155_i4_a4_compiled_graph_applies_samplewise_dca_and_output_group_gain() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;

    let in_dca = InputDevice::new("in-dca", "Mic DCA");
    let in_other = InputDevice::new("in-other", "Mic Other");
    cfg.inputs.push(in_dca);
    cfg.inputs.push(in_other);

    let out_grp = OutputDevice::new("out-grp", "Bus Group");
    let out_other = OutputDevice::new("out-other", "Bus Other");
    cfg.outputs.push(out_grp);
    cfg.outputs.push(out_other);

    let mut dca_group = ChannelGroup::new("grp-dca", "DCA Group", GroupKind::Dca);
    dca_group.member_ids = vec!["in-dca".to_string()];
    let mut out_group = ChannelGroup::new("grp-out", "Out Group", GroupKind::Output);
    out_group.member_ids = vec!["out-grp".to_string()];
    cfg.groups.push(dca_group);
    cfg.groups.push(out_group);

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in-dca", GraphNodeKind::Input, Some("in-dca")),
            node("n-in-other", GraphNodeKind::Input, Some("in-other")),
            node("n-out-other", GraphNodeKind::Output, Some("out-other")),
            node("n-out-grp", GraphNodeKind::Output, Some("out-grp")),
        ],
        edges: vec![
            edge("n-in-dca", "n-out-other"),
            edge("n-in-other", "n-out-grp"),
        ],
        node_groups: Vec::new(),
    });
    let cfg = cfg.normalized();

    let (mut cmd_tx, cmd_rx) = voxid::engine::EngineCommandQueue::new(32);
    let (wf_tx, _) = WaveformRing::new(1024);
    let mut ag = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("AudioGraph");

    let in_buf: Vec<StereoFrame> = vec![[1.0, 1.0]; 128];
    let inputs: [&[StereoFrame]; 2] = [&in_buf, &in_buf];
    let mut out0: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut out1: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut monitor: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];

    // Settle initial startup ramp.
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 2] = [&mut out0, &mut out1];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    let base0 = out0[127][0];
    let base1 = out1[127][0];
    assert!(base0 > 0.1 && base1 > 0.1);

    // Mute DCA group (GroupId(0)) and set Output group (GroupId(1)) to -6 dB.
    cmd_tx
        .push(EngineCommand::SetGroupMute {
            id: GroupId(0),
            muted: true,
        })
        .unwrap();
    cmd_tx
        .push(EngineCommand::SetGroupGainDb {
            id: GroupId(1),
            gain_db: -6.0,
        })
        .unwrap();

    // First block after command: both must ramp smoothly per sample, not step!
    {
        let mut outs: [&mut [StereoFrame]; 2] = [&mut out0, &mut out1];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    // `out1` (fed by DCA input) must be strictly decreasing across the ramp.
    assert!(
        out1[0][0] > out1[64][0] && out1[64][0] > out1[127][0],
        "DCA group mute must ramp sample-by-sample, got [0]={}, [64]={}, [127]={}",
        out1[0][0],
        out1[64][0],
        out1[127][0]
    );
    // `out0` (Output group) must also ramp sample-by-sample, not step to final value at sample 0.
    assert!(
        out0[0][0] > out0[64][0] && out0[64][0] > out0[127][0],
        "Output group gain must ramp sample-by-sample, got [0]={}, [64]={}, [127]={}",
        out0[0][0],
        out0[64][0],
        out0[127][0]
    );

    // Settle completely.
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 2] = [&mut out0, &mut out1];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    assert!(
        out1[127][0].abs() < 1e-5,
        "DCA group muted output must converge to 0.0, got {}",
        out1[127][0]
    );
    let expected_out_grp = base0 * db_to_linear(-6.0);
    assert!(
        (out0[127][0] - expected_out_grp).abs() < 1e-3,
        "Output group -6 dB expected {expected_out_grp}, got {}",
        out0[127][0]
    );
}

#[test]
fn adr0155_i5_a5_apply_snapshot_syncs_groups_sends_and_master_gain_linear() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;
    let in_dev = InputDevice::new("in-1", "Mic");
    let out_dev = OutputDevice::new("out-1", "Stream");
    cfg.inputs.push(in_dev);
    cfg.outputs.push(out_dev);
    let mut grp = ChannelGroup::new("grp-1", "Group 1", GroupKind::Output);
    grp.member_ids = vec!["out-1".to_string()];
    cfg.groups.push(grp);
    cfg.sends.push(MixerSend {
        input_id: "in-1".to_string(),
        output_id: "out-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-in", GraphNodeKind::Input, Some("in-1")),
            node("n-out", GraphNodeKind::Output, Some("out-1")),
        ],
        edges: vec![edge("n-in", "n-out")],
        node_groups: Vec::new(),
    });
    let cfg = cfg.normalized();

    let (mut cmd_tx, cmd_rx) = voxid::engine::EngineCommandQueue::new(32);
    let (wf_tx, _) = WaveformRing::new(1024);
    let mut ag = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("AudioGraph");

    let in_buf: Vec<StereoFrame> = vec![[1.0, 1.0]; 128];
    let inputs: [&[StereoFrame]; 1] = [&in_buf];
    let mut out0: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut monitor: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];

    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out0];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    let baseline = out0[127][0];
    assert!(baseline > 0.1, "expected non-zero baseline, got {baseline}");

    // Build a snapshot with bus muted at -6 dB and group at -6 dB.
    let mut snap_cfg = cfg.clone();
    snap_cfg.groups[0].gain_db = -6.0;
    snap_cfg.outputs[0].gain_db = -6.0;
    snap_cfg.outputs[0].mute = true;
    snap_cfg.sends[0].level_db = -3.0;
    snap_cfg.sends[0].tap = SendTap::PreFader;
    let snapshot = config_to_snapshot(&snap_cfg).expect("snapshot");

    cmd_tx.push(EngineCommand::ApplySnapshot(snapshot)).unwrap();
    {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out0];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }

    // Unmute the bus right after ApplySnapshot: it must restore to -6 dB (bus) * -6 dB (group),
    // NOT the pre-snapshot 0 dB bus master_gain_linear!
    cmd_tx
        .push(EngineCommand::SetBusMute {
            id: BusId(0),
            muted: false,
        })
        .unwrap();
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out0];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    let expected = baseline * db_to_linear(-6.0) * db_to_linear(-6.0);
    assert!(
        (out0[127][0] - expected).abs() < 1e-2,
        "expected {expected} (-12 dB combined), got {}",
        out0[127][0]
    );
}

#[test]
fn adr0155_i5_a5_apply_snapshot_without_graph_syncs_input_sends() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;
    let mut in_dev = InputDevice::new("in-1", "Mic");
    in_dev.gain_db = -6.0;
    cfg.inputs.push(in_dev);
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.sends.push(MixerSend {
        input_id: "in-1".to_string(),
        output_id: "out-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.graph = None;
    let cfg = cfg.normalized();

    let (mut cmd_tx, cmd_rx) = voxid::engine::EngineCommandQueue::new(32);
    let (wf_tx, _) = WaveformRing::new(1024);
    let mut ag = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("AudioGraph");

    let in_buf: Vec<StereoFrame> = vec![[1.0, 1.0]; 128];
    let inputs: [&[StereoFrame]; 1] = [&in_buf];
    let mut out0: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut monitor: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];

    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out0];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    let post_fader_level = out0[127][0];
    let expected_post_fader = std::f32::consts::FRAC_1_SQRT_2 * db_to_linear(-6.0);
    assert!(
        (post_fader_level - expected_post_fader).abs() < 1e-2,
        "expected PostFader -6 dB with center pan law (~{expected_post_fader}), got {post_fader_level}"
    );

    // Update send to PreFader and -3 dB via ApplySnapshot.
    let mut snap_cfg = cfg.clone();
    snap_cfg.sends[0].level_db = -3.0;
    snap_cfg.sends[0].tap = SendTap::PreFader;
    let snapshot = config_to_snapshot(&snap_cfg).expect("snapshot");
    cmd_tx.push(EngineCommand::ApplySnapshot(snapshot)).unwrap();

    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out0];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    let expected = db_to_linear(-3.0);
    assert!(
        (out0[127][0] - expected).abs() < 1e-2,
        "PreFader -3 dB send should bypass input -6 dB fader and output {expected}, got {}",
        out0[127][0]
    );
}

#[test]
fn adr0155_i6_a5_clear_ducking_rules_clears_compiled_graph_rules() {
    let mut cfg = VoxidConfig::default();
    cfg.audio.sample_rate = 48_000;
    cfg.audio.buffer_frames = 128;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.inputs.push(InputDevice::new("bgm", "BGM"));
    cfg.outputs.push(OutputDevice::new("stream", "Stream"));
    cfg.ducking.push(SidechainDuckingConfig {
        id: "duck-1".to_string(),
        enabled: true,
        trigger_source_id: "mic".to_string(),
        target_id: DuckingTarget::Input("bgm".to_string()),
        threshold_db: -40.0,
        range_db: -24.0,
        ratio: 10.0,
        attack_ms: 1.0,
        hold_ms: 0.0,
        release_ms: 10.0,
    });
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            node("n-mic", GraphNodeKind::Input, Some("mic")),
            node("n-bgm", GraphNodeKind::Input, Some("bgm")),
            node("n-out", GraphNodeKind::Output, Some("stream")),
        ],
        edges: vec![edge("n-bgm", "n-out")],
        node_groups: Vec::new(),
    });
    let cfg = cfg.normalized();

    let (mut cmd_tx, cmd_rx) = voxid::engine::EngineCommandQueue::new(32);
    let (wf_tx, _) = WaveformRing::new(1024);
    let mut ag = AudioGraph::from_config(&cfg, cmd_rx, wf_tx).expect("AudioGraph");

    let mic_idx = cfg.inputs.iter().position(|d| d.id == "mic").unwrap();
    let bgm_idx = cfg.inputs.iter().position(|d| d.id == "bgm").unwrap();
    let mic_buf: Vec<StereoFrame> = vec![[0.8, 0.8]; 128];
    let bgm_buf: Vec<StereoFrame> = vec![[1.0, 1.0]; 128];
    let silent_mic: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut inputs: [&[StereoFrame]; 2] = [&[]; 2];
    inputs[mic_idx] = &mic_buf;
    inputs[bgm_idx] = &bgm_buf;
    let mut silent_inputs: [&[StereoFrame]; 2] = [&[]; 2];
    silent_inputs[mic_idx] = &silent_mic;
    silent_inputs[bgm_idx] = &bgm_buf;
    let mut out0: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];
    let mut monitor: Vec<StereoFrame> = vec![[0.0, 0.0]; 128];

    // Measure un-ducked baseline with silent mic first.
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out0];
        ag.process_block(&silent_inputs, &mut outs, &mut monitor, 128);
    }
    let baseline = out0[127][0];
    assert!(baseline > 0.1);

    // Process enough blocks with loud mic for ducking to engage.
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out0];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    assert!(
        out0[127][0] < baseline * 0.6,
        "ducking should attenuate BGM before ClearDuckingRules, got {} (baseline {})",
        out0[127][0],
        baseline
    );

    // Send ClearDuckingRules.
    cmd_tx.push(EngineCommand::ClearDuckingRules).unwrap();
    for _ in 0..20 {
        let mut outs: [&mut [StereoFrame]; 1] = [&mut out0];
        ag.process_block(&inputs, &mut outs, &mut monitor, 128);
    }
    assert!(ag.ducking_rules().is_empty());
    assert!(
        (out0[127][0] - baseline).abs() < 1e-3,
        "after ClearDuckingRules, compiled_graph ducking must stop attenuating, got {} (baseline {})",
        out0[127][0],
        baseline
    );
}
