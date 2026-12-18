//! Unit and integration tests for ADR 0078 (`VoxidConfig::input_order` and `edit::reorder_input_and_group`).

use voxid::config::{
    ChannelGroup, GroupKind, InputDevice, InputSourceKind, OutputDevice, VoxidConfig,
};
use voxid::edit::{self, DeviceKind, EditError, InputReorderTarget};

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic-1", "Mic 1"));
    cfg.inputs.push(InputDevice::new("mic-2", "Mic 2"));
    cfg.inputs.push(InputDevice::new("mic-3", "Mic 3"));
    cfg.outputs.push(OutputDevice::new("bus-1", "Bus 1"));
    cfg.groups.push(ChannelGroup {
        id: "grp-a".to_string(),
        name: "Group A".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["mic-1".to_string(), "mic-2".to_string()],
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
fn adr0078_i2_a1_edit_reorder_to_top_before_after_and_group_transfer() {
    let cfg = sample_config();

    // 1. Move grouped input `mic-2` to Top and unassign from group.
    let moved_top =
        edit::reorder_input_and_group(&cfg, "mic-2", &InputReorderTarget::Top, Some(None))
            .expect("move mic-2 to top");
    assert_eq!(
        moved_top.effective_input_order(),
        vec!["mic-2", "mic-1", "mic-3"]
    );
    assert_eq!(moved_top.groups[0].member_ids, vec!["mic-1"]);
    // Canonical `inputs` order stays sorted by id (I1).
    let canonical_ids: Vec<&str> = moved_top.inputs.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(canonical_ids, vec!["mic-1", "mic-2", "mic-3"]);

    // 2. Move `mic-3` After `mic-1` without changing group (`None`).
    let moved_after = edit::reorder_input_and_group(
        &cfg,
        "mic-3",
        &InputReorderTarget::After("mic-1".to_string()),
        None,
    )
    .expect("move mic-3 after mic-1");
    assert_eq!(
        moved_after.effective_input_order(),
        vec!["mic-1", "mic-3", "mic-2"]
    );
    assert_eq!(moved_after.groups[0].member_ids, vec!["mic-1", "mic-2"]);

    // 3. Move ungrouped `mic-3` Before `mic-2` and assign to `grp-a`.
    let moved_into_group = edit::reorder_input_and_group(
        &cfg,
        "mic-3",
        &InputReorderTarget::Before("mic-2".to_string()),
        Some(Some("grp-a")),
    )
    .expect("move mic-3 before mic-2 into grp-a");
    assert_eq!(
        moved_into_group.effective_input_order(),
        vec!["mic-1", "mic-3", "mic-2"]
    );
    assert_eq!(
        moved_into_group.groups[0].member_ids,
        vec!["mic-1", "mic-2", "mic-3"]
    );

    // 4. Move `mic-1` to Bottom.
    let moved_bottom = edit::reorder_input_and_group(
        &moved_into_group,
        "mic-1",
        &InputReorderTarget::Bottom,
        Some(None),
    )
    .expect("move mic-1 to bottom");
    assert_eq!(
        moved_bottom.effective_input_order(),
        vec!["mic-3", "mic-2", "mic-1"]
    );
    assert_eq!(moved_bottom.groups[0].member_ids, vec!["mic-2", "mic-3"]);

    // 5. Self-drop (`Before("mic-2")` on `"mic-2"`) is a no-op.
    let self_drop = edit::reorder_input_and_group(
        &cfg,
        "mic-2",
        &InputReorderTarget::Before("mic-2".to_string()),
        None,
    )
    .expect("self drop is no-op");
    assert_eq!(
        self_drop.effective_input_order(),
        cfg.effective_input_order()
    );
    assert_eq!(self_drop.groups, cfg.groups);

    // 6. Output ID or unknown ID must be rejected.
    assert!(matches!(
        edit::reorder_input_and_group(&cfg, "bus-1", &InputReorderTarget::Top, None),
        Err(EditError::InputOnlyOperation { id }) if id == "bus-1"
    ));
    assert!(matches!(
        edit::reorder_input_and_group(
            &cfg,
            "mic-1",
            &InputReorderTarget::Before("bus-1".to_string()),
            None,
        ),
        Err(EditError::InputOnlyOperation { id }) if id == "bus-1"
    ));
    assert!(matches!(
        edit::reorder_input_and_group(&cfg, "missing", &InputReorderTarget::Top, None),
        Err(EditError::DeviceNotFound { .. })
    ));
    assert!(matches!(
        edit::reorder_input_and_group(
            &cfg,
            "mic-1",
            &InputReorderTarget::Top,
            Some(Some("missing-grp")),
        ),
        Err(EditError::GroupNotFound { id }) if id == "missing-grp"
    ));

    // 7. add_device / add_file_audio_input / remove_device keep input_order consistent.
    let added = edit::add_device(&moved_top, DeviceKind::Input, "mic-4", "Mic 4").unwrap();
    assert_eq!(
        added.effective_input_order(),
        vec!["mic-2", "mic-1", "mic-3", "mic-4"]
    );
    let added_file = edit::add_file_audio_input(
        &added,
        "file-1",
        "BGM File",
        InputSourceKind::LoopAudio,
        "/tmp/bgm.wav",
        false,
    )
    .unwrap();
    assert_eq!(
        added_file.effective_input_order(),
        vec!["mic-2", "mic-1", "mic-3", "mic-4", "file-1"]
    );
    let removed = edit::remove_device(&added_file, Some(DeviceKind::Input), "mic-2").unwrap();
    assert_eq!(
        removed.effective_input_order(),
        vec!["mic-1", "mic-3", "mic-4", "file-1"]
    );
}

#[test]
fn adr0078_i3_a3_config_input_order_roundtrip_compat_and_normalization() {
    // Legacy config without `input_order` loads cleanly and serializes byte-identically.
    let base = sample_config();
    let base_toml = base.to_toml_string().unwrap();
    assert!(
        !base_toml.contains("input_order"),
        "empty input_order should be omitted from TOML"
    );
    let parsed_legacy = VoxidConfig::from_toml_str(&base_toml).unwrap();
    assert!(parsed_legacy.input_order.is_empty());
    assert_eq!(
        parsed_legacy.effective_input_order(),
        vec!["mic-1", "mic-2", "mic-3"]
    );
    assert_eq!(parsed_legacy.to_toml_string().unwrap(), base_toml);

    // Non-empty `input_order` with stale/duplicate IDs normalizes by pruning stale & duplicates
    // while preserving user relative order and keeping `inputs` sorted canonically.
    let mut custom = base.clone();
    custom.input_order = vec![
        "mic-3".to_string(),
        "deleted-mic".to_string(),
        "mic-1".to_string(),
        "mic-3".to_string(),
    ];
    let norm = custom.normalized();
    assert_eq!(norm.input_order, vec!["mic-3", "mic-1"]);
    assert_eq!(
        norm.effective_input_order(),
        vec!["mic-3", "mic-1", "mic-2"]
    );
    let norm_inputs: Vec<&str> = norm.inputs.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(norm_inputs, vec!["mic-1", "mic-2", "mic-3"]);

    // Roundtrip TOML serialization preserves `input_order`.
    let custom_toml = norm.to_toml_string().unwrap();
    assert!(custom_toml.contains("input_order"));
    let reparsed = VoxidConfig::from_toml_str(&custom_toml).unwrap();
    assert_eq!(reparsed.input_order, vec!["mic-3", "mic-1"]);
    assert_eq!(
        reparsed.effective_input_order(),
        vec!["mic-3", "mic-1", "mic-2"]
    );
}
