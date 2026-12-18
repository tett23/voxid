//! Unit and integration tests for ADR 0099 (`VoxidConfig::output_order` and `edit::reorder_channel_and_group`).

use voxid::config::{ChannelGroup, GroupKind, InputDevice, OutputDevice, VoxidConfig};
use voxid::edit::{self, ChannelReorderTarget, DeviceKind, EditError};

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));
    cfg.inputs.push(InputDevice::new("mic-3", "Mic 3"));
    cfg.outputs.push(OutputDevice::new("bus-1", "Bus 1"));
    cfg.outputs.push(OutputDevice::new("bus-2", "Bus 2"));
    cfg.outputs.push(OutputDevice::new("bus-3", "Bus 3"));
    cfg.groups.push(ChannelGroup {
        id: "in-grp".to_string(),
        name: "Input Group".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["mic-1".to_string(), "mic-2".to_string()],
        gain_db: 0.0,
        mute: false,
        enabled: true,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.groups.push(ChannelGroup {
        id: "out-grp".to_string(),
        name: "Output Group".to_string(),
        kind: GroupKind::Output,
        member_ids: vec!["bus-1".to_string(), "bus-2".to_string()],
        gain_db: 0.0,
        mute: false,
        enabled: true,
        solo: false,
        monitor: false,
        collapsed: false,
    });
    cfg.normalized()
}

#[test]
fn adr0099_i2_a1_edit_reorder_channel_and_group_input_and_output() {
    let cfg = sample_config();

    // 1. Output: move grouped `bus-2` to Top and unassign from `out-grp`.
    let out_top = edit::reorder_channel_and_group(
        &cfg,
        DeviceKind::Output,
        "bus-2",
        &ChannelReorderTarget::Top,
        Some(None),
    )
    .expect("move bus-2 to top");
    assert_eq!(
        out_top.effective_output_order(),
        vec!["bus-2", "bus-1", "bus-3"]
    );
    let out_grp = out_top.groups.iter().find(|g| g.id == "out-grp").unwrap();
    assert_eq!(out_grp.member_ids, vec!["bus-1"]);
    // Canonical `outputs` order remains sorted by id (I1).
    let canonical_out_ids: Vec<&str> = out_top.outputs.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(canonical_out_ids, vec!["bus-1", "bus-2", "bus-3"]);
    // Input order and input group are untouched.
    assert_eq!(out_top.effective_input_order(), cfg.effective_input_order());
    assert_eq!(
        out_top
            .groups
            .iter()
            .find(|g| g.id == "in-grp")
            .unwrap()
            .member_ids,
        vec!["mic-1", "mic-2"]
    );

    // 2. Output: move ungrouped `bus-3` After `bus-2` inside `out-grp`.
    let out_into_grp = edit::reorder_channel_and_group(
        &cfg,
        DeviceKind::Output,
        "bus-3",
        &ChannelReorderTarget::After("bus-2".to_string()),
        Some(Some("out-grp")),
    )
    .expect("move bus-3 after bus-2 into out-grp");
    assert_eq!(
        out_into_grp.effective_output_order(),
        vec!["bus-1", "bus-2", "bus-3"]
    );
    assert_eq!(
        out_into_grp
            .groups
            .iter()
            .find(|g| g.id == "out-grp")
            .unwrap()
            .member_ids,
        vec!["bus-1", "bus-2", "bus-3"]
    );

    // 3. Output: move `bus-3` Before `bus-1` without changing group (`None`).
    let out_before = edit::reorder_channel_and_group(
        &out_into_grp,
        DeviceKind::Output,
        "bus-3",
        &ChannelReorderTarget::Before("bus-1".to_string()),
        None,
    )
    .expect("move bus-3 before bus-1");
    assert_eq!(
        out_before.effective_output_order(),
        vec!["bus-3", "bus-1", "bus-2"]
    );
    assert_eq!(
        out_before
            .groups
            .iter()
            .find(|g| g.id == "out-grp")
            .unwrap()
            .member_ids,
        vec!["bus-1", "bus-2", "bus-3"]
    );

    // 4. Output: move `bus-1` to Bottom and unassign from `out-grp`.
    let out_bottom = edit::reorder_channel_and_group(
        &out_before,
        DeviceKind::Output,
        "bus-1",
        &ChannelReorderTarget::Bottom,
        Some(None),
    )
    .expect("move bus-1 to bottom");
    assert_eq!(
        out_bottom.effective_output_order(),
        vec!["bus-3", "bus-2", "bus-1"]
    );
    assert_eq!(
        out_bottom
            .groups
            .iter()
            .find(|g| g.id == "out-grp")
            .unwrap()
            .member_ids,
        vec!["bus-2", "bus-3"]
    );

    // 5. Input via shared `reorder_channel_and_group`.
    let in_top = edit::reorder_channel_and_group(
        &cfg,
        DeviceKind::Input,
        "mic-2",
        &ChannelReorderTarget::Top,
        Some(None),
    )
    .expect("move mic-2 to top");
    assert_eq!(
        in_top.effective_input_order(),
        vec!["mic-2", "mic-1", "mic-3"]
    );
    assert_eq!(
        in_top
            .groups
            .iter()
            .find(|g| g.id == "in-grp")
            .unwrap()
            .member_ids,
        vec!["mic-1"]
    );

    // 6. Self-drop is a no-op.
    let self_drop = edit::reorder_channel_and_group(
        &cfg,
        DeviceKind::Output,
        "bus-2",
        &ChannelReorderTarget::Before("bus-2".to_string()),
        None,
    )
    .expect("self drop is no-op");
    assert_eq!(
        self_drop.effective_output_order(),
        cfg.effective_output_order()
    );
    assert_eq!(self_drop.groups, cfg.groups);

    // 7. Direction mismatches and missing devices/groups are rejected without mutating input.
    assert!(matches!(
        edit::reorder_channel_and_group(
            &cfg,
            DeviceKind::Output,
            "mic-1",
            &ChannelReorderTarget::Top,
            None,
        ),
        Err(EditError::OutputOnlyOperation { id }) if id == "mic-1"
    ));
    assert!(matches!(
        edit::reorder_channel_and_group(
            &cfg,
            DeviceKind::Output,
            "bus-1",
            &ChannelReorderTarget::Before("mic-1".to_string()),
            None,
        ),
        Err(EditError::OutputOnlyOperation { id }) if id == "mic-1"
    ));
    assert!(matches!(
        edit::reorder_channel_and_group(
            &cfg,
            DeviceKind::Input,
            "bus-1",
            &ChannelReorderTarget::Top,
            None,
        ),
        Err(EditError::InputOnlyOperation { id }) if id == "bus-1"
    ));
    assert!(matches!(
        edit::reorder_channel_and_group(
            &cfg,
            DeviceKind::Output,
            "bus-1",
            &ChannelReorderTarget::Top,
            Some(Some("in-grp")),
        ),
        Err(EditError::GroupDirectionMismatch { group_id, device_id })
            if group_id == "in-grp" && device_id == "bus-1"
    ));
    assert!(matches!(
        edit::reorder_channel_and_group(
            &cfg,
            DeviceKind::Input,
            "mic-1",
            &ChannelReorderTarget::Top,
            Some(Some("out-grp")),
        ),
        Err(EditError::GroupDirectionMismatch { group_id, device_id })
            if group_id == "out-grp" && device_id == "mic-1"
    ));
    assert!(matches!(
        edit::reorder_channel_and_group(
            &cfg,
            DeviceKind::Output,
            "missing-bus",
            &ChannelReorderTarget::Top,
            None,
        ),
        Err(EditError::DeviceNotFound {
            kind: Some(DeviceKind::Output),
            id,
        }) if id == "missing-bus"
    ));
    assert!(matches!(
        edit::reorder_channel_and_group(
            &cfg,
            DeviceKind::Output,
            "bus-1",
            &ChannelReorderTarget::Top,
            Some(Some("missing-grp")),
        ),
        Err(EditError::GroupNotFound { id }) if id == "missing-grp"
    ));

    // 8. `add_device` and `remove_device` keep `output_order` consistent.
    let added = edit::add_device(&out_top, DeviceKind::Output, "bus-4", "Bus 4").unwrap();
    assert_eq!(
        added.effective_output_order(),
        vec!["bus-2", "bus-1", "bus-3", "bus-4"]
    );
    let removed = edit::remove_device(&added, Some(DeviceKind::Output), "bus-1").unwrap();
    assert_eq!(
        removed.effective_output_order(),
        vec!["bus-2", "bus-3", "bus-4"]
    );
    assert!(!removed.output_order.contains(&"bus-1".to_string()));
}

#[test]
fn adr0099_i3_a3_config_output_order_compat_and_normalization() {
    // Legacy config without `output_order` loads cleanly and serializes byte-identically.
    let cfg = sample_config();
    let base_toml = cfg.to_toml_string().expect("serialize base");
    assert!(
        !base_toml.contains("output_order"),
        "empty output_order should be omitted from TOML"
    );
    let parsed_legacy = VoxidConfig::from_toml_str(&base_toml).expect("parse legacy");
    assert!(parsed_legacy.output_order.is_empty());
    assert_eq!(
        parsed_legacy.effective_output_order(),
        vec!["bus-1", "bus-2", "bus-3"]
    );
    assert_eq!(
        parsed_legacy.to_toml_string().expect("reserialize"),
        base_toml
    );

    // Non-empty `output_order` with stale/duplicate IDs normalizes by pruning stale & duplicates
    // while keeping user-defined order (NOT sorted alphabetically), and keeps canonical `outputs` sorted.
    let mut custom = cfg.clone();
    custom.output_order = vec![
        "bus-3".to_string(),
        "deleted-bus".to_string(),
        "bus-1".to_string(),
        "bus-3".to_string(),
    ];
    let norm = custom.normalized();
    assert_eq!(norm.output_order, vec!["bus-3", "bus-1"]);
    assert_eq!(
        norm.effective_output_order(),
        vec!["bus-3", "bus-1", "bus-2"]
    );
    assert_eq!(
        norm.outputs
            .iter()
            .map(|d| d.id.as_str())
            .collect::<Vec<_>>(),
        vec!["bus-1", "bus-2", "bus-3"]
    );

    // Roundtrip TOML serialization preserves `output_order`.
    let custom_toml = norm.to_toml_string().expect("serialize custom");
    assert!(custom_toml.contains("output_order"));
    let reparsed = VoxidConfig::from_toml_str(&custom_toml).expect("reparse custom");
    assert_eq!(reparsed.output_order, vec!["bus-3", "bus-1"]);
    assert_eq!(
        reparsed.effective_output_order(),
        vec!["bus-3", "bus-1", "bus-2"]
    );
}
