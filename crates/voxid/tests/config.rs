//! Tests for ADR 0001 (docs/adr/0001-crate-layout-cli-and-plaintext-config.md):
//! configuration model, deterministic TOML serialization, and validation.

#[cfg(not(target_os = "wasi"))]
use std::process::Command;

use voxid::config::{
    AudioSettings, ChannelGroup, GroupKind, InputDevice, MixerSend, OutputDevice, SCHEMA_VERSION,
    SendTap, ValidationError, VoxidConfig,
};
#[cfg(not(target_arch = "wasm32"))]
use voxid::edit::{self, DeviceKind};

fn empty_config() -> VoxidConfig {
    VoxidConfig {
        schema_version: SCHEMA_VERSION,
        audio: AudioSettings {
            sample_rate: 48_000,
            buffer_frames: 256,
            ..Default::default()
        },
        active_snapshot: None,
        active_profile: None,
        monitor_device: None,
        inputs: vec![],
        outputs: vec![],
        groups: vec![],
        sends: vec![],
        graph: None,
        assets: Default::default(),
        howling_guard: Default::default(),
        window_bounds: None,
        ui_layout: Default::default(),
        recording: Default::default(),
        ducking: Vec::new(),
        master_eq: Default::default(),
        ..Default::default()
    }
}

fn send(input_id: &str, output_id: &str) -> MixerSend {
    MixerSend {
        input_id: input_id.to_string(),
        output_id: output_id.to_string(),
        level_db: -3.5,
        tap: SendTap::PostFader,
        enabled: true,
    }
}

fn group(id: &str, members: &[&str]) -> ChannelGroup {
    ChannelGroup {
        id: id.to_string(),
        name: format!("Group {id}"),
        kind: GroupKind::Dca,
        member_ids: members.iter().map(|m| m.to_string()).collect(),
        enabled: true,
        gain_db: 0.0,
        mute: false,
        solo: false,
        monitor: false,
        collapsed: false,
    }
}

fn populated_config() -> VoxidConfig {
    let mut mic = InputDevice::new("mic-main", "Main Mic");
    mic.gain_db = -6.0;
    mic.pan = -0.25;
    mic.delay_ms = 12.5;
    mic.driver_device = Some("BuiltInMicrophoneDevice".to_string());
    let mut obs = OutputDevice::new("obs", "OBS");
    obs.mute = true;
    VoxidConfig {
        active_snapshot: Some("stream-default".to_string()),
        active_profile: Some("robot".to_string()),
        inputs: vec![mic, InputDevice::new("synth", "Synth")],
        outputs: vec![OutputDevice::new("monitor", "Monitor"), obs],
        groups: vec![group("voices", &["mic-main", "synth"])],
        sends: vec![send("mic-main", "monitor"), send("mic-main", "obs")],
        ..empty_config()
    }
}

#[test]
fn adr0001_i1_config_toml_roundtrip() {
    for config in [empty_config(), populated_config()] {
        let config = config.normalized();
        config.validate().expect("fixture must be valid");
        let text = config.to_toml_string().expect("serialize");
        let parsed = VoxidConfig::from_toml_str(&text).expect("deserialize");
        assert_eq!(parsed, config, "roundtrip mismatch for:\n{text}");
    }
}

#[test]
fn adr0001_i1_roundtrip_of_unsorted_config_equals_normalized_form() {
    let mut config = populated_config();
    config.inputs.reverse();
    config.outputs.reverse();
    config.sends.reverse();
    let text = config.to_toml_string().expect("serialize");
    let parsed = VoxidConfig::from_toml_str(&text).expect("deserialize");
    assert_eq!(parsed, config.normalized());
}

#[test]
fn adr0001_i2_deterministic_serialization_order() {
    let a = populated_config();
    let mut b = populated_config();
    b.inputs.reverse();
    b.outputs.reverse();
    b.sends.reverse();
    b.groups[0].member_ids.reverse();
    b.groups.insert(0, group("all", &["obs"]));
    let mut a = a;
    a.groups.push(group("all", &["obs"]));
    assert_ne!(a, b);
    assert_eq!(a.to_toml_string().unwrap(), b.to_toml_string().unwrap());

    // One input and one output added in reverse order.
    let mut c = empty_config();
    c.inputs.push(InputDevice::new("in", "In"));
    c.outputs.push(OutputDevice::new("out", "Out"));
    let mut d = empty_config();
    d.outputs.push(OutputDevice::new("out", "Out"));
    d.inputs.push(InputDevice::new("in", "In"));
    assert_eq!(c.to_toml_string().unwrap(), d.to_toml_string().unwrap());

    // Same input, same bytes, every time.
    let first = a.to_toml_string().unwrap();
    assert_eq!(first, a.clone().to_toml_string().unwrap());
}

#[test]
fn adr0001_i3_rejects_empty_or_duplicate_device_ids() {
    let mut empty_input = empty_config();
    empty_input.inputs.push(InputDevice::new("", "Nameless"));
    assert!(matches!(
        empty_input.validate(),
        Err(ValidationError::EmptyId { .. })
    ));

    let mut empty_output = empty_config();
    empty_output.outputs.push(OutputDevice::new("", "Nameless"));
    assert!(matches!(
        empty_output.validate(),
        Err(ValidationError::EmptyId { .. })
    ));

    let mut dup_input = empty_config();
    dup_input.inputs.push(InputDevice::new("mic", "A"));
    dup_input.inputs.push(InputDevice::new("mic", "B"));
    assert!(matches!(
        dup_input.validate(),
        Err(ValidationError::DuplicateId { .. })
    ));

    let mut dup_output = empty_config();
    dup_output.outputs.push(OutputDevice::new("out", "A"));
    dup_output.outputs.push(OutputDevice::new("out", "B"));
    assert!(matches!(
        dup_output.validate(),
        Err(ValidationError::DuplicateId { .. })
    ));

    // Uniqueness is per collection: an input and an output may share an id.
    let mut shared = empty_config();
    shared.inputs.push(InputDevice::new("loop", "Loop in"));
    shared.outputs.push(OutputDevice::new("loop", "Loop out"));
    assert_eq!(shared.validate(), Ok(()));

    // A single valid device is accepted.
    let mut one = empty_config();
    one.inputs.push(InputDevice::new("mic", "Mic"));
    assert_eq!(one.validate(), Ok(()));
}

#[test]
fn adr0001_i3_rejects_unsupported_schema_version() {
    let mut config = empty_config();
    config.schema_version = 2;
    assert!(matches!(
        config.validate(),
        Err(ValidationError::UnsupportedSchemaVersion { found: 2 })
    ));
}

#[test]
fn adr0001_i4_rejects_dangling_mixer_send_references() {
    let mut base = empty_config();
    base.inputs.push(InputDevice::new("mic", "Mic"));
    base.outputs.push(OutputDevice::new("obs", "OBS"));

    let mut ok = base.clone();
    ok.sends.push(send("mic", "obs"));
    assert_eq!(ok.validate(), Ok(()));

    let mut bad_output = base.clone();
    bad_output.sends.push(send("mic", "missing"));
    assert!(matches!(
        bad_output.validate(),
        Err(ValidationError::DanglingSendOutput { .. })
    ));

    let mut bad_input = base.clone();
    bad_input.sends.push(send("missing", "obs"));
    assert!(matches!(
        bad_input.validate(),
        Err(ValidationError::DanglingSendInput { .. })
    ));

    // An output id is not a valid input reference.
    let mut crossed = base;
    crossed.sends.push(send("obs", "mic"));
    assert!(crossed.validate().is_err());
}

#[test]
fn adr0001_i5_rejects_dangling_group_member_references() {
    let mut base = empty_config();
    base.inputs.push(InputDevice::new("mic", "Mic"));
    base.outputs.push(OutputDevice::new("obs", "OBS"));

    let mut ok = base.clone();
    ok.groups.push(group("g", &["mic"]));
    let mut out_grp = group("g-out", &["obs"]);
    out_grp.kind = GroupKind::Output;
    ok.groups.push(out_grp);
    assert_eq!(ok.validate(), Ok(()));

    let mut empty_members = base.clone();
    empty_members.groups.push(group("g", &[]));
    assert_eq!(empty_members.validate(), Ok(()));

    let mut bad = base;
    bad.groups.push(group("g", &["mic", "ghost"]));
    assert!(matches!(
        bad.validate(),
        Err(ValidationError::DanglingGroupMember { .. })
    ));
}

#[cfg(not(target_os = "wasi"))]
#[test]
fn adr0001_a1_a2_core_library_without_gui_dependencies() {
    // A2: the configuration API is usable from the library alone.
    let config = VoxidConfig::default();
    let config = edit::add_device(&config, DeviceKind::Input, "mic", "Mic").unwrap();
    let config = edit::add_device(&config, DeviceKind::Output, "obs", "OBS").unwrap();
    let config = edit::set_gain(&config, None, "mic", -6.0).unwrap();
    let config = edit::set_enabled(&config, Some(DeviceKind::Output), "obs", false).unwrap();
    config.validate().unwrap();
    let text = config.to_toml_string().unwrap();
    let parsed = VoxidConfig::from_toml_str(&text).unwrap();
    parsed.validate().unwrap();
    assert_eq!(parsed, config);
    assert!(edit::add_device(&parsed, DeviceKind::Input, "mic", "Dup").is_err());

    // A2: the dependency graph of `voxid` contains neither GPUI nor clap.
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = Command::new(cargo)
        .args([
            "tree",
            "--package",
            "voxid",
            "--all-features",
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run cargo tree");
    assert!(
        output.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let tree = String::from_utf8(output.stdout).unwrap();
    let names: Vec<&str> = tree
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    assert!(names.contains(&"voxid"), "unexpected tree:\n{tree}");
    for forbidden in ["gpui", "clap", "voxid-cli", "voxid-gui"] {
        assert!(
            !names.contains(&forbidden),
            "`voxid` must not depend on {forbidden}:\n{tree}"
        );
    }
}

#[test]
fn window_bounds_visibility_checks_displays() {
    let displays = vec![(0.0, 0.0, 1920.0, 1080.0)];

    // Valid on-screen bounds
    let visible = voxid::config::WindowBoundsConfig {
        x: 100.0,
        y: 80.0,
        width: 1200.0,
        height: 800.0,
        display_uuid: None,
    };
    assert!(visible.is_visible_within_displays(&displays));

    // Completely off-screen to the right
    let off_right = voxid::config::WindowBoundsConfig {
        x: 2400.0,
        y: 100.0,
        width: 1200.0,
        height: 800.0,
        display_uuid: None,
    };
    assert!(!off_right.is_visible_within_displays(&displays));

    // Titlebar above display top edge
    let off_top = voxid::config::WindowBoundsConfig {
        x: 100.0,
        y: -50.0,
        width: 1200.0,
        height: 800.0,
        display_uuid: None,
    };
    assert!(!off_top.is_visible_within_displays(&displays));

    // Too small
    let too_small = voxid::config::WindowBoundsConfig {
        x: 100.0,
        y: 100.0,
        width: 200.0,
        height: 150.0,
        display_uuid: None,
    };
    assert!(!too_small.is_visible_within_displays(&displays));
}
