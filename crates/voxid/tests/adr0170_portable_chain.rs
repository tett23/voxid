//! Tests for root ADR 0170: hardware-independent portable DSP chain TOML import/export.

use std::collections::BTreeMap;

use voxid::chain::{
    ChainApplyMode, ChainApplyOptions, ChainExportOptions, ChainImportError, ChainSlotMapping,
    FORBIDDEN_KEYS, MAX_CHAIN_BYTES, MAX_CHAIN_EDGES, MAX_CHAIN_GROUPS, MAX_CHAIN_NODES,
    PORTABLE_CHAIN_FORMAT_VERSION, apply_portable_chain, auto_map_slots,
    check_embedded_voice_profile_conflicts, export_portable_chain, parse_portable_chain,
    summarize_preset,
};
use voxid::config::{
    AppAudioSelector, AudioFileSourceConfig, AudioGraphConfig, EqBandConfig, EqFilterType,
    GraphEdgeConfig, GraphNodeConfig, GraphNodeKind, GraphPortRef, InputDevice, InputSourceKind,
    NodeGroupConfig, NodePosition, OutputDevice, OutputTargetKind, ParametricEqConfig,
    VoiceProfileConfig, VoxidConfig, WindowBoundsConfig,
};

fn source_config_with_secrets_and_dsp() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();

    let mut mic = InputDevice::new("usb-mic-sender", "USB Mic /dev/secret");
    mic.driver_device = Some("AppleUSBAudioEngine:Sender:12345".to_string());
    mic.source_kind = InputSourceKind::PhysicalDevice;
    mic.app_selector = Some(AppAudioSelector {
        bundle_id: Some("com.sender.secretapp".to_string()),
        process_name: Some("SecretApp".to_string()),
        pid: Some(4242),
    });
    mic.audio_file = Some(AudioFileSourceConfig {
        path: "/Users/sender/private/sample.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });
    cfg.inputs.push(mic);

    let mut out = OutputDevice::new("stream-out-sender", "Sender Bus");
    out.driver_device = Some("VirtualBus:SenderUID:9999".to_string());
    out.target_kind = OutputTargetKind::Virtual;
    cfg.outputs.push(out);

    cfg.monitor_device = Some("MonitorUID:Sender:7777".to_string());
    cfg.recording.output_dir = Some("/Users/sender/Recordings".to_string());
    cfg.local_bridge.enabled = true;
    cfg.local_bridge.auth_token = Some("super-secret-bridge-token".to_string());
    cfg.obs_websocket.enabled = true;
    cfg.obs_websocket.password = Some("obs-super-secret-password".to_string());
    cfg.obs_websocket.password_env = Some("SENDER_OBS_PASS".to_string());
    cfg.window_bounds = Some(WindowBoundsConfig {
        x: 120.0,
        y: 80.0,
        width: 1440.0,
        height: 900.0,
        display_uuid: Some("DISPLAY-UUID-SENDER".to_string()),
    });
    cfg.active_config_profile = Some("sender-profile".to_string());
    cfg.master_eq = ParametricEqConfig {
        bypass: false,
        bands: vec![EqBandConfig {
            enabled: true,
            filter_type: EqFilterType::Peaking,
            freq_hz: 1200.0,
            gain_db: 2.5,
            q: 1.4,
            slope_db_oct: 12,
        }],
    };
    cfg.howling_guard.threshold_dbfs = -6.0;

    let mut gain_params = BTreeMap::new();
    gain_params.insert("gain_db".to_string(), toml::Value::Float(-3.0));
    gain_params.insert(
        "path".to_string(),
        toml::Value::String("/leak/path".to_string()),
    );
    gain_params.insert(
        "file".to_string(),
        toml::Value::String("leak.wav".to_string()),
    );
    gain_params.insert(
        "auth_token".to_string(),
        toml::Value::String("leak-token".to_string()),
    );

    let mut reverb_params = BTreeMap::new();
    reverb_params.insert("room_size".to_string(), toml::Value::Float(0.45));
    reverb_params.insert("mix_pct".to_string(), toml::Value::Float(25.0));

    let mut vp_params = BTreeMap::new();
    vp_params.insert(
        "profile_id".to_string(),
        toml::Value::String("anime-voice".to_string()),
    );

    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "in-sender".to_string(),
                kind: GraphNodeKind::Input,
                label: Some("AppleUSBAudioEngine:Sender:12345".to_string()),
                device_id: Some("usb-mic-sender".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 40.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "grp-gate".to_string(),
                kind: GraphNodeKind::NoiseGate,
                label: Some("Gate".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 200.0, y: 80.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "grp-comp".to_string(),
                kind: GraphNodeKind::Compressor,
                label: Some("Comp".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 200.0, y: 160.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "gain-1".to_string(),
                kind: GraphNodeKind::GainPan,
                label: Some("Trim".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 340.0, y: 80.0 },
                params: gain_params,
            },
            GraphNodeConfig {
                id: "reverb-1".to_string(),
                kind: GraphNodeKind::Reverb,
                label: Some("Room".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 460.0, y: 80.0 },
                params: reverb_params,
            },
            GraphNodeConfig {
                id: "vp-1".to_string(),
                kind: GraphNodeKind::VoiceProfile,
                label: Some("Voice".to_string()),
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 580.0, y: 80.0 },
                params: vp_params,
            },
            GraphNodeConfig {
                id: "out-sender".to_string(),
                kind: GraphNodeKind::Output,
                label: Some("VirtualBus:SenderUID:9999".to_string()),
                device_id: Some("stream-out-sender".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 740.0, y: 80.0 },
                params: BTreeMap::new(),
            },
        ],
        node_groups: vec![NodeGroupConfig {
            id: "vocal-strip".to_string(),
            name: "Vocal Strip".to_string(),
            node_ids: vec!["grp-gate".to_string(), "grp-comp".to_string()],
            enabled: true,
            bypass: false,
            position: NodePosition { x: 200.0, y: 120.0 },
        }],
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "in-sender".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "vocal-strip".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "vocal-strip".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "gain-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "gain-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "reverb-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "reverb-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "vp-1".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "vp-1".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "out-sender".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
    });

    cfg
}

fn minimal_preset_toml(extra_body: &str) -> String {
    format!(
        r#"format_version = 1

[metadata]
name = "Minimal Chain"
author = "Tester"

[[slots.inputs]]
id = "mic-1"
label = "Main Mic"

[[slots.outputs]]
id = "out-1"
label = "Stream Out"
{extra_body}"#
    )
}

#[test]
fn adr0170_i1_a1_export_strips_secrets_and_roundtrips_onto_different_hardware() {
    let sender = source_config_with_secrets_and_dsp();
    let embedded_vp = VoiceProfileConfig::new("anime-voice", "Anime Voice");

    let preset = export_portable_chain(
        &sender,
        &ChainExportOptions {
            name: "Agency Clean Mic".to_string(),
            author: Some("Audio Team".to_string()),
            description: Some("Clean broadcast chain".to_string()),
            tags: vec!["voice".to_string(), "stream".to_string()],
            include_master_eq: None, // auto-included because non-default
            include_howling_guard: true,
            include_voice_profiles: true,
            available_voice_profiles: vec![
                embedded_vp.clone(),
                VoiceProfileConfig::new("unused-voice", "Unused"),
            ],
        },
    )
    .expect("export should succeed");

    let toml_text = preset.to_toml_string().expect("serialize should succeed");

    for forbidden in FORBIDDEN_KEYS {
        assert!(
            !toml_text.contains(forbidden),
            "exported TOML leaked forbidden key `{forbidden}`:\n{toml_text}"
        );
    }
    for secret in [
        "AppleUSBAudioEngine:Sender:12345",
        "VirtualBus:SenderUID:9999",
        "MonitorUID:Sender:7777",
        "/Users/sender/private/sample.wav",
        "/Users/sender/Recordings",
        "com.sender.secretapp",
        "super-secret-bridge-token",
        "obs-super-secret-password",
        "SENDER_OBS_PASS",
        "DISPLAY-UUID-SENDER",
        "/leak/path",
        "leak.wav",
        "leak-token",
        "unused-voice",
    ] {
        assert!(
            !toml_text.contains(secret),
            "exported TOML leaked sensitive value `{secret}`:\n{toml_text}"
        );
    }

    assert_eq!(preset.slots.inputs.len(), 1);
    assert_eq!(preset.slots.inputs[0].id, "mic-1");
    assert_eq!(preset.slots.inputs[0].label, "Input 1");
    assert_eq!(
        preset.slots.inputs[0].suggested_source_kind,
        Some(InputSourceKind::PhysicalDevice)
    );
    assert_eq!(preset.slots.outputs.len(), 1);
    assert_eq!(preset.slots.outputs[0].id, "out-1");
    assert_eq!(preset.slots.outputs[0].label, "Output 1");
    assert_eq!(preset.embedded_voice_profiles, vec![embedded_vp.clone()]);

    let parsed = parse_portable_chain(&toml_text).expect("re-parse must succeed");
    let summary = summarize_preset(&parsed);
    assert!(summary.included_en.contains("Reverb"));
    assert!(summary.included_ja.contains("リバーブ"));
    assert!(summary.has_master_eq);
    assert!(summary.has_howling_guard);

    // Build a receiver config with completely different hardware UIDs and secrets.
    let mut receiver = VoxidConfig::default();
    let mut r_mic = InputDevice::new("xlr-receiver", "Receiver XLR");
    r_mic.driver_device = Some("Focusrite:Receiver:55555".to_string());
    r_mic.source_kind = InputSourceKind::PhysicalDevice;
    receiver.inputs.push(r_mic);
    let mut r_out = OutputDevice::new("bus-receiver", "Receiver Bus");
    r_out.driver_device = Some("VirtualBus:Receiver:8888".to_string());
    r_out.target_kind = OutputTargetKind::Virtual;
    receiver.outputs.push(r_out);
    receiver.local_bridge.auth_token = Some("receiver-token".to_string());

    let auto_map = auto_map_slots(&receiver, &parsed);
    assert_eq!(
        auto_map.inputs.get("mic-1").map(String::as_str),
        Some("xlr-receiver")
    );
    assert_eq!(
        auto_map.outputs.get("out-1").map(String::as_str),
        Some("bus-receiver")
    );

    let applied = apply_portable_chain(
        &receiver,
        &parsed,
        &auto_map,
        &ChainApplyOptions {
            mode: ChainApplyMode::ReplaceGraph,
            apply_master_eq: true,
            apply_howling_guard: true,
        },
    )
    .expect("apply should succeed");

    // Receiver machine-local secrets remain intact.
    assert_eq!(
        applied.local_bridge.auth_token.as_deref(),
        Some("receiver-token")
    );
    assert_eq!(applied.master_eq, sender.master_eq);
    assert_eq!(applied.howling_guard, sender.howling_guard);

    let r_graph = applied.graph.as_ref().expect("graph present");
    let intermediate_kinds: Vec<(String, GraphNodeKind)> = r_graph
        .nodes
        .iter()
        .filter(|n| !matches!(n.kind, GraphNodeKind::Input | GraphNodeKind::Output))
        .map(|n| (n.id.clone(), n.kind))
        .collect();
    let expected_kinds: Vec<(String, GraphNodeKind)> = parsed
        .nodes
        .iter()
        .map(|n| (n.id.clone(), n.kind))
        .collect();
    assert_eq!(intermediate_kinds, expected_kinds);
    assert_eq!(r_graph.node_groups.len(), 1);
    assert_eq!(r_graph.node_groups[0].id, "vocal-strip");
    assert_eq!(
        r_graph.node_groups[0].node_ids,
        vec!["grp-gate".to_string(), "grp-comp".to_string()]
    );

    let gain_node = r_graph.nodes.iter().find(|n| n.id == "gain-1").unwrap();
    assert_eq!(
        gain_node.params.get("gain_db"),
        Some(&toml::Value::Float(-3.0))
    );
    assert!(!gain_node.params.contains_key("path"));
    assert!(!gain_node.params.contains_key("file"));
    assert!(!gain_node.params.contains_key("auth_token"));

    // Verify InsertIntoCurrent prefixes colliding node & group IDs cleanly.
    let inserted =
        apply_portable_chain(&applied, &parsed, &auto_map, &ChainApplyOptions::default())
            .expect("insert into current with collision should succeed");
    let i_graph = inserted.graph.as_ref().unwrap();
    assert_eq!(i_graph.node_groups.len(), 2);
    assert!(i_graph.node_groups.iter().any(|g| g.id == "vocal-strip"));
    assert!(
        i_graph
            .node_groups
            .iter()
            .any(|g| g.id == "chain-vocal-strip")
    );

    // Verify embedded voice profile conflict detection.
    let mut existing_vp = embedded_vp;
    existing_vp.name = "Different Local Voice".to_string();
    let conflicts = check_embedded_voice_profile_conflicts(&parsed, &[existing_vp]);
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].id, "anime-voice");
}

#[test]
fn adr0170_i2_a2_size_and_count_limits_enforce_exact_boundaries() {
    // Byte size boundary: 262_144 passes, 262_145 fails.
    let base = minimal_preset_toml("");
    assert!(base.len() < MAX_CHAIN_BYTES);
    let exact_pad = MAX_CHAIN_BYTES - base.len();
    let exact_toml = format!("{base}{}", " ".repeat(exact_pad));
    assert_eq!(exact_toml.len(), MAX_CHAIN_BYTES);
    assert!(parse_portable_chain(&exact_toml).is_ok());

    let over_toml = format!("{exact_toml} ");
    assert_eq!(over_toml.len(), MAX_CHAIN_BYTES + 1);
    assert!(matches!(
        parse_portable_chain(&over_toml),
        Err(ChainImportError::InputTooLarge { .. })
    ));

    // Node count boundary: 128 passes, 129 fails.
    let make_nodes = |count: usize| -> String {
        let mut s = String::new();
        for i in 0..count {
            s.push_str(&format!(
                "\n[[nodes]]\nid = \"n-{i}\"\nkind = \"gain_pan\"\nposition = {{ x = 100.0, y = 100.0 }}\n"
            ));
        }
        s
    };
    assert!(parse_portable_chain(&minimal_preset_toml(&make_nodes(MAX_CHAIN_NODES))).is_ok());
    assert!(matches!(
        parse_portable_chain(&minimal_preset_toml(&make_nodes(MAX_CHAIN_NODES + 1))),
        Err(ChainImportError::LimitExceeded { ref kind, found, limit })
            if kind == "nodes" && found == MAX_CHAIN_NODES + 1 && limit == MAX_CHAIN_NODES
    ));

    // Edge count boundary: 512 passes, 513 fails.
    // Use 16 input slots * 33 output slots = 528 distinct valid edges.
    let make_edges_toml = |edge_count: usize| -> String {
        let mut s = String::from("format_version = 1\n\n[metadata]\nname = \"Edges\"\n");
        for i in 0..20 {
            s.push_str(&format!(
                "\n[[slots.inputs]]\nid = \"in-{i}\"\nlabel = \"In {i}\"\n"
            ));
        }
        for o in 0..30 {
            s.push_str(&format!(
                "\n[[slots.outputs]]\nid = \"out-{o}\"\nlabel = \"Out {o}\"\n"
            ));
        }
        let mut emitted = 0;
        'outer: for i in 0..20 {
            for o in 0..30 {
                if emitted >= edge_count {
                    break 'outer;
                }
                s.push_str(&format!(
                    "\n[[edges]]\nfrom = {{ node_id = \"in-{i}\", port = \"out\" }}\nto = {{ node_id = \"out-{o}\", port = \"in\" }}\n"
                ));
                emitted += 1;
            }
        }
        s
    };
    assert!(parse_portable_chain(&make_edges_toml(MAX_CHAIN_EDGES)).is_ok());
    assert!(matches!(
        parse_portable_chain(&make_edges_toml(MAX_CHAIN_EDGES + 1)),
        Err(ChainImportError::LimitExceeded { ref kind, found, limit })
            if kind == "edges" && found == MAX_CHAIN_EDGES + 1 && limit == MAX_CHAIN_EDGES
    ));

    // Group count boundary: 32 passes, 33 fails.
    let make_groups = |count: usize| -> String {
        let mut s = String::new();
        for i in 0..count {
            s.push_str(&format!(
                "\n[[node_groups]]\nid = \"g-{i}\"\nname = \"Group {i}\"\nposition = {{ x = 100.0, y = 100.0 }}\n"
            ));
        }
        s
    };
    assert!(parse_portable_chain(&minimal_preset_toml(&make_groups(MAX_CHAIN_GROUPS))).is_ok());
    assert!(matches!(
        parse_portable_chain(&minimal_preset_toml(&make_groups(MAX_CHAIN_GROUPS + 1))),
        Err(ChainImportError::LimitExceeded { ref kind, found, limit })
            if kind == "node_groups" && found == MAX_CHAIN_GROUPS + 1 && limit == MAX_CHAIN_GROUPS
    ));
}

#[test]
fn adr0170_i2_a2_forbidden_and_unknown_keys_rejected_with_plain_errors() {
    for key in [
        "auth_token",
        "driver_device",
        "password",
        "audio_file",
        "network_audio",
    ] {
        let bad = minimal_preset_toml(&format!("\n{key} = \"bad\"\n"));
        let err = parse_portable_chain(&bad).expect_err("forbidden key must be rejected");
        assert!(
            matches!(err, ChainImportError::ForbiddenField { .. }),
            "expected ForbiddenField for {key}, got {err:?}"
        );
        let ja = err.user_message_ja();
        let en = err.user_message_en();
        assert!(ja.contains(key) && en.contains(key));
        assert!(!ja.contains("serde") && !en.contains("serde"));
        assert!(!ja.contains("backtrace") && !en.contains("backtrace"));
    }

    let path_param = minimal_preset_toml(
        r#"
[[nodes]]
id = "n1"
kind = "gain_pan"
position = { x = 100.0, y = 100.0 }
params = { path = "/etc/passwd" }
"#,
    );
    assert!(matches!(
        parse_portable_chain(&path_param),
        Err(ChainImportError::ForbiddenField { .. })
    ));

    let unknown = minimal_preset_toml("\nevil_key = 123\n");
    let err = parse_portable_chain(&unknown).expect_err("unknown key must be rejected");
    assert_eq!(
        err,
        ChainImportError::UnknownField {
            key: "evil_key".to_string()
        }
    );
    assert!(err.user_message_ja().contains("evil_key"));
    assert!(err.user_message_en().contains("evil_key"));
    assert!(!err.user_message_en().contains("serde"));

    let syntax = "format_version = [broken";
    let err = parse_portable_chain(syntax).expect_err("syntax error must be rejected");
    assert_eq!(err, ChainImportError::SyntaxError);
    assert!(!err.user_message_en().contains("TOML parse error"));
    assert!(!err.user_message_ja().contains("expected"));
}

#[test]
fn adr0170_i3_a2_format_version_and_min_voxid_version_rejected() {
    for bad_ver in [0u32, PORTABLE_CHAIN_FORMAT_VERSION + 1] {
        let toml_text =
            format!("format_version = {bad_ver}\n\n[metadata]\nname = \"Bad Version\"\n");
        let err = parse_portable_chain(&toml_text).expect_err("unsupported version must fail");
        assert_eq!(
            err,
            ChainImportError::UnsupportedFormatVersion { found: bad_ver }
        );
        assert!(err.user_message_ja().contains("更新"));
        assert!(err.user_message_en().contains("update"));
    }

    let future_app = r#"
format_version = 1

[metadata]
name = "Future App"
min_voxid_version = "99.0.0"
"#;
    let err = parse_portable_chain(future_app).expect_err("future min_voxid_version must fail");
    assert!(matches!(
        err,
        ChainImportError::IncompatibleAppVersion { ref required, .. } if required == "99.0.0"
    ));
    assert!(err.user_message_ja().contains("99.0.0"));
    assert!(err.user_message_en().contains("99.0.0"));
}

#[test]
fn adr0170_i4_invalid_params_topology_and_missing_slot_roll_back() {
    // Out-of-range gain_db
    let bad_gain = minimal_preset_toml(
        r#"
[[nodes]]
id = "g1"
kind = "gain_pan"
position = { x = 100.0, y = 100.0 }
params = { gain_db = 999.0 }
"#,
    );
    assert!(matches!(
        parse_portable_chain(&bad_gain),
        Err(ChainImportError::InvalidParameter { ref node, ref key })
            if node == "g1" && key == "gain_db"
    ));

    // Endpoint node kind inside intermediate nodes
    let bad_kind = minimal_preset_toml(
        r#"
[[nodes]]
id = "sneaky"
kind = "input"
position = { x = 100.0, y = 100.0 }
"#,
    );
    assert!(matches!(
        parse_portable_chain(&bad_kind),
        Err(ChainImportError::InvalidTopology { .. })
    ));

    // Cycle in graph edges
    let cycle = minimal_preset_toml(
        r#"
[[nodes]]
id = "a"
kind = "compressor"
position = { x = 100.0, y = 100.0 }

[[nodes]]
id = "b"
kind = "limiter"
position = { x = 200.0, y = 100.0 }

[[edges]]
from = { node_id = "a", port = "out" }
to = { node_id = "b", port = "in" }

[[edges]]
from = { node_id = "b", port = "out" }
to = { node_id = "a", port = "in" }
"#,
    );
    assert!(matches!(
        parse_portable_chain(&cycle),
        Err(ChainImportError::InvalidTopology { .. })
    ));

    // Group violation (direct edge to group member)
    let group_violation = minimal_preset_toml(
        r#"
[[nodes]]
id = "a"
kind = "noise_gate"
position = { x = 100.0, y = 100.0 }

[[node_groups]]
id = "g1"
name = "G1"
node_ids = ["a"]
position = { x = 100.0, y = 100.0 }

[[edges]]
from = { node_id = "mic-1", port = "out" }
to = { node_id = "a", port = "in" }
"#,
    );
    assert!(matches!(
        parse_portable_chain(&group_violation),
        Err(ChainImportError::InvalidTopology { .. })
    ));

    // Missing slot mapping leaves caller config untouched.
    let valid = parse_portable_chain(&minimal_preset_toml("")).unwrap();
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("out", "Out"));
    let snapshot = cfg.clone();

    let missing_map = ChainSlotMapping {
        inputs: BTreeMap::from([("mic-1".to_string(), "mic".to_string())]),
        outputs: BTreeMap::new(),
    };
    let err = apply_portable_chain(&cfg, &valid, &missing_map, &ChainApplyOptions::default())
        .expect_err("missing output slot mapping must fail");
    assert!(matches!(
        err,
        ChainImportError::InvalidSlotMapping { ref slot, .. } if slot == "out-1"
    ));
    assert_eq!(cfg, snapshot);
}
