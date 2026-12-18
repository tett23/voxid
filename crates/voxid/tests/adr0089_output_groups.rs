//! Integration tests for ADR 0089 (Output channel groups: config, edit, audio graph sync, and legacy compat).

use voxid::config::{
    AudioGraphConfig, ChannelGroup, GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef,
    GroupKind, InputDevice, MixerSend, NodePosition, OutputDevice, SendTap, ValidationError,
    VoxidConfig,
};
use voxid::edit::{self, DeviceKind, EditError, InputReorderTarget};
use voxid::engine::{AudioEngineRuntime, EngineCommand, RuntimeMode};
use voxid::mixer::{GroupId, StereoFrame};

fn base_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));
    cfg.outputs.push(OutputDevice::new("bus-1", "Bus 1"));
    cfg.outputs.push(OutputDevice::new("bus-2", "Bus 2"));
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "bus-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "bus-2".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.groups
        .push(ChannelGroup::new("in-grp", "In Group", GroupKind::Dca));
    cfg.groups
        .push(ChannelGroup::new("link-grp", "Link Group", GroupKind::Link));
    cfg.groups
        .push(ChannelGroup::new("out-grp", "Out Group", GroupKind::Output));
    cfg.normalized()
}

#[test]
fn adr0089_i1_config_and_edit_reject_input_output_group_cross_contamination() {
    let cfg = base_config();

    // 1. VoxidConfig::validate rejects input in Output group.
    let mut bad_out_cfg = cfg.clone();
    bad_out_cfg
        .groups
        .iter_mut()
        .find(|g| g.id == "out-grp")
        .unwrap()
        .member_ids
        .push("mic-1".to_string());
    assert_eq!(
        bad_out_cfg.validate(),
        Err(ValidationError::GroupMemberDirectionMismatch {
            group_id: "out-grp".to_string(),
            member_id: "mic-1".to_string(),
        })
    );

    // 2. VoxidConfig::validate rejects output in Dca / Link group.
    let mut bad_dca_cfg = cfg.clone();
    bad_dca_cfg
        .groups
        .iter_mut()
        .find(|g| g.id == "in-grp")
        .unwrap()
        .member_ids
        .push("bus-1".to_string());
    assert_eq!(
        bad_dca_cfg.validate(),
        Err(ValidationError::GroupMemberDirectionMismatch {
            group_id: "in-grp".to_string(),
            member_id: "bus-1".to_string(),
        })
    );

    let mut bad_link_cfg = cfg.clone();
    bad_link_cfg
        .groups
        .iter_mut()
        .find(|g| g.id == "link-grp")
        .unwrap()
        .member_ids
        .push("bus-1".to_string());
    assert_eq!(
        bad_link_cfg.validate(),
        Err(ValidationError::GroupMemberDirectionMismatch {
            group_id: "link-grp".to_string(),
            member_id: "bus-1".to_string(),
        })
    );

    // 3. edit::assign_device_group rejects cross-direction assignment and preserves original config.
    let err = edit::assign_device_group(&cfg, Some(DeviceKind::Input), "mic-1", Some("out-grp"))
        .unwrap_err();
    assert_eq!(
        err,
        EditError::GroupDirectionMismatch {
            group_id: "out-grp".to_string(),
            device_id: "mic-1".to_string(),
        }
    );

    let err = edit::assign_device_group(&cfg, Some(DeviceKind::Output), "bus-1", Some("in-grp"))
        .unwrap_err();
    assert_eq!(
        err,
        EditError::GroupDirectionMismatch {
            group_id: "in-grp".to_string(),
            device_id: "bus-1".to_string(),
        }
    );

    let err = edit::assign_device_group(&cfg, Some(DeviceKind::Output), "bus-1", Some("link-grp"))
        .unwrap_err();
    assert_eq!(
        err,
        EditError::GroupDirectionMismatch {
            group_id: "link-grp".to_string(),
            device_id: "bus-1".to_string(),
        }
    );

    // 4. edit::add_group_member rejects cross-direction membership.
    assert_eq!(
        edit::add_group_member(&cfg, "out-grp", "mic-1").unwrap_err(),
        EditError::GroupDirectionMismatch {
            group_id: "out-grp".to_string(),
            device_id: "mic-1".to_string(),
        }
    );
    assert_eq!(
        edit::add_group_member(&cfg, "in-grp", "bus-1").unwrap_err(),
        EditError::GroupDirectionMismatch {
            group_id: "in-grp".to_string(),
            device_id: "bus-1".to_string(),
        }
    );

    // 5. edit::reorder_input_and_group rejects GroupKind::Output as target_group_id.
    assert_eq!(
        edit::reorder_input_and_group(
            &cfg,
            "mic-1",
            &InputReorderTarget::Top,
            Some(Some("out-grp"))
        )
        .unwrap_err(),
        EditError::GroupDirectionMismatch {
            group_id: "out-grp".to_string(),
            device_id: "mic-1".to_string(),
        }
    );

    // 6. edit::set_group_monitor only allows Output groups; edit::set_group_solo rejects Output groups.
    assert_eq!(
        edit::set_group_monitor(&cfg, "in-grp", true).unwrap_err(),
        EditError::OutputGroupOnlyOperation {
            id: "in-grp".to_string(),
        }
    );
    assert_eq!(
        edit::set_group_solo(&cfg, "out-grp", true).unwrap_err(),
        EditError::InputGroupOnlyOperation {
            id: "out-grp".to_string(),
        }
    );

    // Valid operations succeed.
    let updated =
        edit::assign_device_group(&cfg, Some(DeviceKind::Output), "bus-1", Some("out-grp"))
            .unwrap();
    let updated = edit::set_group_monitor(&updated, "out-grp", true).unwrap();
    assert!(
        updated
            .groups
            .iter()
            .find(|g| g.id == "out-grp")
            .unwrap()
            .monitor
    );
    assert_eq!(
        updated
            .groups
            .iter()
            .find(|g| g.id == "out-grp")
            .unwrap()
            .member_ids,
        vec!["bus-1".to_string()]
    );
}

fn run_blocks_and_measure(
    rt: &mut AudioEngineRuntime,
    blocks: usize,
    frames: usize,
    input_sample: StereoFrame,
) -> (StereoFrame, StereoFrame, StereoFrame) {
    let in_buf = vec![input_sample; frames];
    let mut out1 = vec![[0.0_f32, 0.0_f32]; frames];
    let mut out2 = vec![[0.0_f32, 0.0_f32]; frames];
    let mut mon = vec![[0.0_f32, 0.0_f32]; frames];
    for _ in 0..blocks {
        out1.fill([0.0, 0.0]);
        out2.fill([0.0, 0.0]);
        mon.fill([0.0, 0.0]);
        rt.process_block(
            &[&in_buf, &in_buf],
            &mut [&mut out1, &mut out2],
            &mut mon,
            frames,
        );
    }
    (out1[frames - 1], out2[frames - 1], mon[frames - 1])
}

#[test]
fn adr0089_i2_a3_audio_graph_output_group_gain_enable_and_monitor_sync() {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("bus-1", "Bus 1"));
    cfg.outputs.push(OutputDevice::new("bus-2", "Bus 2"));
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "bus-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "bus-2".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    let mut out_grp = ChannelGroup::new("out-grp", "Out Group", GroupKind::Output);
    out_grp.member_ids.push("bus-1".to_string());
    cfg.groups.push(out_grp);
    let cfg = cfg.normalized();

    // --- Legacy mixer path ---
    let mut rt =
        AudioEngineRuntime::new_in_process(cfg.clone(), RuntimeMode::EmbeddedInGui).unwrap();
    let out_gid: GroupId = rt.group_id("out-grp").expect("out-grp id");

    // Baseline: both buses at 0 dB (center pan applies 1/sqrt(2) = ~0.35355), monitor off.
    let base = 0.5 * std::f32::consts::FRAC_1_SQRT_2;
    let (b1, b2, mon) = run_blocks_and_measure(&mut rt, 30, 128, [0.5, 0.5]);
    assert!((b1[0] - base).abs() < 1e-3, "b1={b1:?}");
    assert!((b2[0] - base).abs() < 1e-3, "b2={b2:?}");
    assert!(mon[0].abs() < 1e-5, "mon={mon:?}");

    // SetGroupGainDb (-6.02 dB -> ~0.5x) affects bus-1 only.
    rt.send_command(EngineCommand::SetGroupGainDb {
        id: out_gid,
        gain_db: -6.0206,
    })
    .unwrap();
    let (b1, b2, _) = run_blocks_and_measure(&mut rt, 40, 128, [0.5, 0.5]);
    assert!((b1[0] - base * 0.5).abs() < 1e-2, "b1 after -6dB={b1:?}");
    assert!((b2[0] - base).abs() < 1e-3, "b2 unaffected={b2:?}");

    // SetGroupEnabled(false) silences bus-1; SetGroupEnabled(true) restores -6dB gain.
    rt.send_command(EngineCommand::SetGroupEnabled {
        id: out_gid,
        enabled: false,
    })
    .unwrap();
    let (b1, b2, _) = run_blocks_and_measure(&mut rt, 40, 128, [0.5, 0.5]);
    assert!(b1[0].abs() < 1e-4, "b1 disabled={b1:?}");
    assert!((b2[0] - base).abs() < 1e-3, "b2 unaffected={b2:?}");

    rt.send_command(EngineCommand::SetGroupEnabled {
        id: out_gid,
        enabled: true,
    })
    .unwrap();
    let (b1, _, _) = run_blocks_and_measure(&mut rt, 40, 128, [0.5, 0.5]);
    assert!((b1[0] - base * 0.5).abs() < 1e-2, "b1 re-enabled={b1:?}");

    // SetGroupMonitor(true) routes bus-1 (and not bus-2) into monitor output.
    rt.send_command(EngineCommand::SetGroupMonitor {
        id: out_gid,
        monitor: true,
    })
    .unwrap();
    let (b1, _, mon) = run_blocks_and_measure(&mut rt, 10, 128, [0.5, 0.5]);
    assert!((mon[0] - b1[0]).abs() < 1e-4, "mon={mon:?}, b1={b1:?}");

    // --- Compiled graph path ---
    let mut cg_cfg = cfg;
    cg_cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("Mic 1".to_string()),
                device_id: Some("mic-1".to_string()),
                position: NodePosition { x: 0.0, y: 0.0 },
                enabled: true,
                bypass: false,
                params: Default::default(),
            },
            GraphNodeConfig {
                id: "n-out1".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("Bus 1".to_string()),
                device_id: Some("bus-1".to_string()),
                position: NodePosition { x: 200.0, y: 0.0 },
                enabled: true,
                bypass: false,
                params: Default::default(),
            },
            GraphNodeConfig {
                id: "n-out2".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("Bus 2".to_string()),
                device_id: Some("bus-2".to_string()),
                position: NodePosition { x: 200.0, y: 100.0 },
                enabled: true,
                bypass: false,
                params: Default::default(),
            },
        ],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out2".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
        node_groups: Vec::new(),
    });
    let mut cg_rt = AudioEngineRuntime::new_in_process(cg_cfg, RuntimeMode::EmbeddedInGui).unwrap();
    let cg_gid = cg_rt.group_id("out-grp").expect("out-grp id");

    cg_rt
        .send_command(EngineCommand::SetGroupGainDb {
            id: cg_gid,
            gain_db: -6.0206,
        })
        .unwrap();
    let (b1, b2, mon) = run_blocks_and_measure(&mut cg_rt, 40, 128, [0.5, 0.5]);
    assert!((b1[0] - base * 0.5).abs() < 1e-2, "cg b1={b1:?}");
    assert!((b2[0] - base).abs() < 1e-3, "cg b2={b2:?}");
    assert!(mon[0].abs() < 1e-5, "cg mon off={mon:?}");

    cg_rt
        .send_command(EngineCommand::SetGroupEnabled {
            id: cg_gid,
            enabled: false,
        })
        .unwrap();
    let (b1, _, _) = run_blocks_and_measure(&mut cg_rt, 40, 128, [0.5, 0.5]);
    assert!(b1[0].abs() < 1e-4, "cg b1 disabled={b1:?}");

    cg_rt
        .send_command(EngineCommand::SetGroupEnabled {
            id: cg_gid,
            enabled: true,
        })
        .unwrap();
    cg_rt
        .send_command(EngineCommand::SetGroupMonitor {
            id: cg_gid,
            monitor: true,
        })
        .unwrap();
    let (b1, _, mon) = run_blocks_and_measure(&mut cg_rt, 40, 128, [0.5, 0.5]);
    assert!((b1[0] - base * 0.5).abs() < 1e-2, "cg b1 re-enabled={b1:?}");
    assert!((mon[0] - b1[0]).abs() < 1e-4, "cg mon={mon:?}, b1={b1:?}");
}

#[test]
fn adr0089_i3_legacy_config_roundtrip_and_existing_input_group_preservation() {
    let mut legacy_cfg = VoxidConfig::default();
    legacy_cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    legacy_cfg.outputs.push(OutputDevice::new("bus-1", "Bus 1"));
    let mut dca = ChannelGroup::new("dca-1", "DCA 1", GroupKind::Dca);
    dca.member_ids.push("mic-1".to_string());
    dca.gain_db = -6.0206;
    legacy_cfg.groups.push(dca);
    legacy_cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "bus-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    let legacy_toml = legacy_cfg.to_toml_string().unwrap();
    let groups_section = legacy_toml
        .split("[[groups]]")
        .nth(1)
        .unwrap()
        .split("\n[")
        .next()
        .unwrap();
    assert!(
        !groups_section.contains("monitor"),
        "monitor=false must be omitted for byte-identical legacy serialization:\n{groups_section}"
    );

    let parsed = VoxidConfig::from_toml_str(&legacy_toml).expect("parse legacy config");
    assert!(!parsed.groups[0].monitor);
    assert_eq!(parsed.to_toml_string().unwrap(), legacy_toml);

    // Mixing in an Output group does not break Input DCA group gain or solo.
    let mut mixed = parsed.clone();
    let mut out_grp = ChannelGroup::new("out-grp", "Out Group", GroupKind::Output);
    out_grp.member_ids.push("bus-1".to_string());
    mixed.groups.push(out_grp);

    let mut rt = AudioEngineRuntime::new_in_process(mixed, RuntimeMode::EmbeddedInGui).unwrap();
    let dca_gid = rt.group_id("dca-1").unwrap();
    let expected_dca = 0.5 * std::f32::consts::FRAC_1_SQRT_2 * 0.5;
    let (b1, _, mon) = run_blocks_and_measure(&mut rt, 30, 128, [0.5, 0.5]);
    assert!((b1[0] - expected_dca).abs() < 1e-2, "dca -6dB b1={b1:?}");
    assert!(mon[0].abs() < 1e-5);

    rt.send_command(EngineCommand::SetGroupSolo {
        id: dca_gid,
        solo: true,
    })
    .unwrap();
    let (_, _, mon) = run_blocks_and_measure(&mut rt, 10, 128, [0.5, 0.5]);
    assert!((mon[0] - expected_dca).abs() < 1e-2, "dca solo mon={mon:?}");
}
