//! Unit/integration tests for ADR 0010 (`voxid::config` and `voxid::edit`).

use voxid::config::{GroupKind, InputSoloMode, SendTap, VoxidConfig};
use voxid::edit::{self, DeviceKind, EditError};

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg = edit::add_device(&cfg, DeviceKind::Input, "mic-1", "Mic 1").unwrap();
    cfg = edit::add_device(&cfg, DeviceKind::Output, "bus-1", "Bus 1").unwrap();
    cfg
}

#[test]
fn adr0010_i1_pan_and_delay_bounds_reject_invalid_values() {
    let cfg = sample_config();

    // Pan boundary values: -1.0 and 1.0 succeed
    let left = edit::set_input_pan(&cfg, "mic-1", -1.0).unwrap();
    assert_eq!(left.inputs[0].pan, -1.0);
    let right = edit::set_input_pan(&cfg, "mic-1", 1.0).unwrap();
    assert_eq!(right.inputs[0].pan, 1.0);

    // Invalid pan values: -1.01, 1.01, NaN, INFINITY
    for bad in [-1.01_f32, 1.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let err = edit::set_input_pan(&cfg, "mic-1", bad).unwrap_err();
        assert!(
            matches!(err, EditError::InvalidPan { .. }),
            "expected InvalidPan for {bad}, got {err:?}"
        );
    }

    // Delay boundary values: 0.0 and 500.0 succeed
    let d0 = edit::set_input_delay(&cfg, "mic-1", 0.0).unwrap();
    assert_eq!(d0.inputs[0].delay_ms, 0.0);
    let d500 = edit::set_input_delay(&cfg, "mic-1", 500.0).unwrap();
    assert_eq!(d500.inputs[0].delay_ms, 500.0);

    // Invalid delay values: -0.1, 500.1, NaN, INFINITY
    for bad in [-0.1_f32, 500.1, f32::NAN, f32::INFINITY] {
        let err = edit::set_input_delay(&cfg, "mic-1", bad).unwrap_err();
        assert!(
            matches!(err, EditError::InvalidDelayMs { .. }),
            "expected InvalidDelayMs for {bad}, got {err:?}"
        );
    }
}

#[test]
fn adr0010_i2_input_only_device_commands_reject_outputs() {
    let mut cfg = VoxidConfig::default();
    cfg = edit::add_device(&cfg, DeviceKind::Output, "bus-1", "Bus 1").unwrap();

    assert_eq!(
        edit::set_input_pan(&cfg, "bus-1", 0.0).unwrap_err(),
        EditError::InputOnlyOperation {
            id: "bus-1".to_string()
        }
    );
    assert_eq!(
        edit::set_input_solo(&cfg, "bus-1", InputSoloMode::Pfl).unwrap_err(),
        EditError::InputOnlyOperation {
            id: "bus-1".to_string()
        }
    );
    assert_eq!(
        edit::set_input_phase(&cfg, "bus-1", true).unwrap_err(),
        EditError::InputOnlyOperation {
            id: "bus-1".to_string()
        }
    );
    assert_eq!(
        edit::set_input_delay(&cfg, "bus-1", 10.0).unwrap_err(),
        EditError::InputOnlyOperation {
            id: "bus-1".to_string()
        }
    );
    assert_eq!(
        edit::set_input_bypass(&cfg, "bus-1", true).unwrap_err(),
        EditError::InputOnlyOperation {
            id: "bus-1".to_string()
        }
    );

    // `set_mute` works on outputs too
    let muted = edit::set_mute(&cfg, Some(DeviceKind::Output), "bus-1", true).unwrap();
    assert!(muted.outputs[0].mute);
}

#[test]
fn adr0010_i3_i4_group_and_send_preserve_referential_integrity() {
    let mut cfg = sample_config();

    // Create group, add member, reject duplicate, reject missing member removal
    cfg = edit::create_group(&cfg, "grp-1", "Voice", GroupKind::Dca).unwrap();
    cfg = edit::add_group_member(&cfg, "grp-1", "mic-1").unwrap();
    assert_eq!(
        edit::add_group_member(&cfg, "grp-1", "mic-1").unwrap_err(),
        EditError::MemberAlreadyInGroup {
            group_id: "grp-1".to_string(),
            member_id: "mic-1".to_string(),
        }
    );
    assert_eq!(
        edit::remove_group_member(&cfg, "grp-1", "bus-1").unwrap_err(),
        EditError::MemberNotInGroup {
            group_id: "grp-1".to_string(),
            member_id: "bus-1".to_string(),
        }
    );
    assert!(edit::add_group_member(&cfg, "grp-1", "ghost").is_err());

    // Group enable, gain, solo
    cfg = edit::set_group_enabled(&cfg, "grp-1", false).unwrap();
    assert!(!cfg.groups[0].enabled);
    cfg = edit::set_group_gain(&cfg, "grp-1", -3.0).unwrap();
    assert_eq!(cfg.groups[0].gain_db, -3.0);
    cfg = edit::set_group_solo(&cfg, "grp-1", true).unwrap();
    assert!(cfg.groups[0].solo);
    cfg.validate().unwrap();

    // Remove member and delete group
    cfg = edit::remove_group_member(&cfg, "grp-1", "mic-1").unwrap();
    assert!(cfg.groups[0].member_ids.is_empty());
    cfg = edit::delete_group(&cfg, "grp-1").unwrap();
    assert!(cfg.groups.is_empty());
    assert_eq!(
        edit::delete_group(&cfg, "grp-1").unwrap_err(),
        EditError::GroupNotFound {
            id: "grp-1".to_string()
        }
    );

    // Send dangling references rejected
    assert!(edit::set_send(&cfg, "ghost", "bus-1", 0.0, None).is_err());
    assert!(edit::set_send(&cfg, "mic-1", "ghost", 0.0, None).is_err());
    assert_eq!(
        edit::remove_send(&cfg, "mic-1", "bus-1").unwrap_err(),
        EditError::SendNotFound {
            input_id: "mic-1".to_string(),
            output_id: "bus-1".to_string(),
        }
    );
}

#[test]
fn adr0010_i5_send_set_tap_defaults_and_preserves_existing() {
    let mut cfg = sample_config();

    // New send without --tap defaults to PostFader
    cfg = edit::set_send(&cfg, "mic-1", "bus-1", -2.0, None).unwrap();
    assert_eq!(cfg.sends.len(), 1);
    assert_eq!(cfg.sends[0].tap, SendTap::PostFader);
    assert_eq!(cfg.sends[0].level_db, -2.0);

    // Update tap to PreFader
    cfg = edit::set_send(&cfg, "mic-1", "bus-1", -4.0, Some(SendTap::PreFader)).unwrap();
    assert_eq!(cfg.sends[0].tap, SendTap::PreFader);

    // Subsequent update without --tap preserves PreFader
    cfg = edit::set_send(&cfg, "mic-1", "bus-1", -6.0, None).unwrap();
    assert_eq!(cfg.sends[0].tap, SendTap::PreFader);
    assert_eq!(cfg.sends[0].level_db, -6.0);

    // Remove send
    cfg = edit::remove_send(&cfg, "mic-1", "bus-1").unwrap();
    assert!(cfg.sends.is_empty());
}

#[test]
fn adr0010_solo_compat_deserialization_and_snapshot_capture() {
    let legacy_toml = r#"schema_version = 1

[audio]
sample_rate = 48000
buffer_frames = 256

[[inputs]]
id = "mic"
name = "Mic"
enabled = true
gain_db = 0.0
pan = 0.0
mute = false
solo = true
phase_invert = false
delay_ms = 0.0
bypass = false

[[outputs]]
id = "bus"
name = "Bus"
enabled = true
gain_db = 0.0
mute = false
"#;
    let parsed = VoxidConfig::from_toml_str(legacy_toml).unwrap();
    assert_eq!(parsed.inputs[0].solo, InputSoloMode::Afl);

    let snap = edit::capture_snapshot(&parsed, "snap-1", "Snap 1").unwrap();
    assert_eq!(snap.id, "snap-1");
    assert_eq!(snap.name, "Snap 1");
    assert_eq!(snap.inputs, parsed.inputs);
    assert_eq!(snap.outputs, parsed.outputs);

    let mut modified = edit::set_input_solo(&parsed, "mic", InputSoloMode::Pfl).unwrap();
    modified = edit::set_bus_gain(&modified, "bus", -5.0).unwrap();
    modified = edit::set_bus_mute(&modified, "bus", true).unwrap();

    let restored = edit::apply_snapshot(&modified, &snap).unwrap();
    assert_eq!(restored.inputs, parsed.inputs);
    assert_eq!(restored.outputs, parsed.outputs);
    assert_eq!(restored.active_snapshot.as_deref(), Some("snap-1"));
}
