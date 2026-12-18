use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, BUILT_IN_VOICE_PRESETS, BuiltInVoicePreset, GraphEdgeConfig, GraphNodeConfig,
    GraphNodeKind, GraphPortRef, InputDevice, NodePosition, OutputDevice, VoiceProfileConfig,
    VoiceTuningMode, VoxidConfig,
};
use voxid::edit;
use voxid::engine::VoiceConversionProcessor;

fn vc_graph_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Stream"));
    cfg.graph = Some(AudioGraphConfig {
        nodes: vec![
            GraphNodeConfig {
                id: "n-in".to_string(),
                kind: GraphNodeKind::Input,
                label: None,
                device_id: Some("in-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 0.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-vc".to_string(),
                kind: GraphNodeKind::VoiceConversion,
                label: None,
                device_id: None,
                enabled: true,
                bypass: false,
                position: NodePosition { x: 160.0, y: 0.0 },
                params: BTreeMap::new(),
            },
            GraphNodeConfig {
                id: "n-out".to_string(),
                kind: GraphNodeKind::Output,
                label: None,
                device_id: Some("out-1".to_string()),
                enabled: true,
                bypass: false,
                position: NodePosition { x: 320.0, y: 0.0 },
                params: BTreeMap::new(),
            },
        ],
        node_groups: Vec::new(),
        edges: vec![
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-in".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-vc".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
            GraphEdgeConfig {
                from: GraphPortRef {
                    node_id: "n-vc".to_string(),
                    port: "out".to_string(),
                },
                to: GraphPortRef {
                    node_id: "n-out".to_string(),
                    port: "in".to_string(),
                },
                enabled: true,
            },
        ],
    });
    cfg.normalized()
}

#[test]
fn adr0069_i1_a1_moe_preset_validation_toml_roundtrip_and_dsp_apply() {
    assert!(BUILT_IN_VOICE_PRESETS.contains(&BuiltInVoicePreset::MoeVoice));
    assert_eq!(
        BuiltInVoicePreset::parse("moe-voice"),
        Some(BuiltInVoicePreset::MoeVoice)
    );
    assert_eq!(
        BuiltInVoicePreset::parse("moe_voice"),
        Some(BuiltInVoicePreset::MoeVoice)
    );
    assert_eq!(
        BuiltInVoicePreset::parse("moe"),
        Some(BuiltInVoicePreset::MoeVoice)
    );
    assert_eq!(BuiltInVoicePreset::parse("unknown"), None);

    let preset = BuiltInVoicePreset::MoeVoice;
    let profile = preset.to_profile_config();
    assert_eq!(profile.id, "moe-voice");
    assert_eq!(profile.name, "萌え声");
    assert_eq!(
        profile.description.as_deref(),
        Some("Moe Voice: bright high-pitch and formant-shifted voice preset")
    );
    assert_eq!(profile.mode, VoiceTuningMode::Manual);
    assert_eq!(profile.params.pitch_semitones, 8.5);
    assert_eq!(profile.params.formant_shift_st, 5.5);
    assert_eq!(profile.params.stereo_width_pct, 100.0);
    assert_eq!(profile.params.mix_pct, 100.0);
    assert_eq!(profile.target_f0_hz, None);
    profile.validate().unwrap();

    let toml_text = profile.to_toml_string().unwrap();
    let roundtrip = VoiceProfileConfig::from_toml_str(&toml_text).unwrap();
    roundtrip.validate().unwrap();
    assert_eq!(roundtrip, profile);

    let custom =
        edit::create_voice_profile_from_preset(preset, Some("custom-moe"), Some("My Moe")).unwrap();
    assert_eq!(custom.id, "custom-moe");
    assert_eq!(custom.name, "My Moe");
    assert_eq!(custom.params, profile.params);
    assert_eq!(custom.mode, VoiceTuningMode::Manual);

    assert!(edit::create_voice_profile_from_preset(preset, Some("../bad"), None).is_err());

    let applied = edit::apply_voice_profile_to_config(&vc_graph_config(), &profile).unwrap();
    assert_eq!(applied.active_profile.as_deref(), Some("moe-voice"));
    let vc_node = applied
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::VoiceConversion)
        .unwrap();
    let proc = VoiceConversionProcessor::from_params(&vc_node.params, 48_000);
    let eff = proc.effective_params();
    assert_eq!(eff.pitch_semitones, 8.5);
    assert_eq!(eff.formant_shift_st, 5.5);
    assert_eq!(eff.stereo_width_pct, 100.0);
    assert_eq!(eff.mix_pct, 100.0);
}
