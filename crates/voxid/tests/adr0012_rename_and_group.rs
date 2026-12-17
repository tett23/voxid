//! Unit tests for ADR 0012 (`voxid::edit` rename and group assignment).

use voxid::config::{AudioGraphConfig, GraphNodeKind, GroupKind, MixerSend, SendTap, VoxidConfig};
use voxid::edit::{self, DeviceKind, EditError};

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg = edit::add_device(&cfg, DeviceKind::Input, "mic-1", "Mic 1").unwrap();
    cfg = edit::add_device(&cfg, DeviceKind::Output, "bus-1", "Bus 1").unwrap();
    cfg = edit::create_group(&cfg, "grp-a", "Group A", GroupKind::Dca).unwrap();
    cfg = edit::create_group(&cfg, "grp-b", "Group B", GroupKind::Dca).unwrap();
    cfg.sends.push(MixerSend {
        input_id: "mic-1".to_string(),
        output_id: "bus-1".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.graph = Some(AudioGraphConfig::from_legacy_sends(&cfg));
    cfg.normalized()
}

#[test]
fn adr0012_i1_rename_rejects_empty_and_whitespace_names() {
    let cfg = sample_config();

    for empty in ["", "  \t\n "] {
        assert_eq!(
            edit::rename_device(&cfg, Some(DeviceKind::Input), "mic-1", empty).unwrap_err(),
            EditError::EmptyName
        );
        assert_eq!(
            edit::rename_device(&cfg, Some(DeviceKind::Output), "bus-1", empty).unwrap_err(),
            EditError::EmptyName
        );
        assert_eq!(
            edit::rename_group(&cfg, "grp-a", empty).unwrap_err(),
            EditError::EmptyName
        );
    }

    assert_eq!(cfg.inputs[0].name, "Mic 1");
    assert_eq!(cfg.outputs[0].name, "Bus 1");
    assert_eq!(cfg.groups[0].name, "Group A");
}

#[test]
fn adr0012_i2_rename_device_and_group_preserves_ids_and_references() {
    let mut cfg = sample_config();
    cfg = edit::assign_device_group(&cfg, Some(DeviceKind::Input), "mic-1", Some("grp-a")).unwrap();

    let cfg = edit::rename_device(&cfg, Some(DeviceKind::Input), "mic-1", "  Main Mic  ").unwrap();
    assert_eq!(cfg.inputs[0].id, "mic-1");
    assert_eq!(cfg.inputs[0].name, "Main Mic");
    assert_eq!(cfg.sends.len(), 1);
    assert_eq!(cfg.sends[0].input_id, "mic-1");
    assert_eq!(cfg.groups[0].member_ids, vec!["mic-1".to_string()]);
    let in_node = cfg
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::Input && n.device_id.as_deref() == Some("mic-1"))
        .unwrap();
    assert_eq!(in_node.label.as_deref(), Some("Main Mic"));
    assert_eq!(cfg.graph.as_ref().unwrap().edges.len(), 1);

    let cfg =
        edit::rename_device(&cfg, Some(DeviceKind::Output), "bus-1", "  Stream Out ").unwrap();
    assert_eq!(cfg.outputs[0].id, "bus-1");
    assert_eq!(cfg.outputs[0].name, "Stream Out");
    let out_node = cfg
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::Output && n.device_id.as_deref() == Some("bus-1"))
        .unwrap();
    assert_eq!(out_node.label.as_deref(), Some("Stream Out"));
    assert_eq!(cfg.graph.as_ref().unwrap().edges.len(), 1);

    let cfg = edit::rename_group(&cfg, "grp-a", "  Lead Vox  ").unwrap();
    assert_eq!(cfg.groups[0].id, "grp-a");
    assert_eq!(cfg.groups[0].name, "Lead Vox");
    assert_eq!(cfg.groups[0].member_ids, vec!["mic-1".to_string()]);
}

#[test]
fn adr0012_i3_assign_device_group_moves_idempotently_and_unassigns() {
    let cfg = sample_config();

    // Unassigned -> Group A
    let cfg =
        edit::assign_device_group(&cfg, Some(DeviceKind::Input), "mic-1", Some("grp-a")).unwrap();
    assert_eq!(cfg.groups[0].member_ids, vec!["mic-1".to_string()]);
    assert!(cfg.groups[1].member_ids.is_empty());

    // Idempotent re-assign to Group A
    let cfg =
        edit::assign_device_group(&cfg, Some(DeviceKind::Input), "mic-1", Some("grp-a")).unwrap();
    assert_eq!(cfg.groups[0].member_ids, vec!["mic-1".to_string()]);
    assert!(cfg.groups[1].member_ids.is_empty());

    // Move from Group A -> Group B
    let cfg =
        edit::assign_device_group(&cfg, Some(DeviceKind::Input), "mic-1", Some("grp-b")).unwrap();
    assert!(cfg.groups[0].member_ids.is_empty());
    assert_eq!(cfg.groups[1].member_ids, vec!["mic-1".to_string()]);

    // Unassign (None)
    let cfg = edit::assign_device_group(&cfg, Some(DeviceKind::Input), "mic-1", None).unwrap();
    assert!(cfg.groups[0].member_ids.is_empty());
    assert!(cfg.groups[1].member_ids.is_empty());
}

#[test]
fn adr0012_i4_assign_device_group_rejects_unknown_device_or_group() {
    let cfg = sample_config();

    let err_dev =
        edit::assign_device_group(&cfg, Some(DeviceKind::Input), "missing-dev", Some("grp-a"))
            .unwrap_err();
    assert!(matches!(err_dev, EditError::DeviceNotFound { .. }));

    let err_grp =
        edit::assign_device_group(&cfg, Some(DeviceKind::Input), "mic-1", Some("missing-grp"))
            .unwrap_err();
    assert!(matches!(err_grp, EditError::GroupNotFound { .. }));

    assert!(cfg.groups[0].member_ids.is_empty());
    assert!(cfg.groups[1].member_ids.is_empty());
}
