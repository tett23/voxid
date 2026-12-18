use std::collections::BTreeMap;

use voxid::config::{
    AudioGraphConfig, BUILT_IN_VOICE_PRESETS, BuiltInVoicePreset, GraphEdgeConfig, GraphNodeConfig,
    GraphNodeKind, GraphPortRef, InputDevice, NodePosition, OutputDevice, SpeakerBaseline,
    VoiceProfileConfig, VoiceTuningMode, VoxidConfig,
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
fn adr0083_i1_a1_ikemen_preset_validation_toml_roundtrip_and_dsp_apply() {
    assert_eq!(
        BUILT_IN_VOICE_PRESETS,
        &[
            BuiltInVoicePreset::MoeVoice,
            BuiltInVoicePreset::IkemenVoice,
            BuiltInVoicePreset::IkemenSampled,
        ]
    );
    assert_eq!(
        BuiltInVoicePreset::parse("ikemen-voice"),
        Some(BuiltInVoicePreset::IkemenVoice)
    );
    assert_eq!(
        BuiltInVoicePreset::parse("ikemen_voice"),
        Some(BuiltInVoicePreset::IkemenVoice)
    );
    assert_eq!(
        BuiltInVoicePreset::parse("ikemen"),
        Some(BuiltInVoicePreset::IkemenVoice)
    );
    assert_eq!(
        BuiltInVoicePreset::parse("IKEMEN-VOICE"),
        Some(BuiltInVoicePreset::IkemenVoice)
    );
    assert_eq!(
        BuiltInVoicePreset::parse("ikemen-sampled"),
        Some(BuiltInVoicePreset::IkemenSampled)
    );
    assert_eq!(
        BuiltInVoicePreset::parse("ikemen_sampled"),
        Some(BuiltInVoicePreset::IkemenSampled)
    );
    assert_eq!(
        BuiltInVoicePreset::parse("IKEMEN-SAMPLED"),
        Some(BuiltInVoicePreset::IkemenSampled)
    );

    // 1. IkemenVoice (Manual)
    let ikemen = BuiltInVoicePreset::IkemenVoice;
    assert_eq!(ikemen.default_target_f0_hz(), None);
    let ikemen_profile = ikemen.to_profile_config();
    assert_eq!(ikemen_profile.id, "ikemen-voice");
    assert_eq!(ikemen_profile.name, "イケボ");
    assert_eq!(
        ikemen_profile.description.as_deref(),
        Some("Ikemen Voice: deep low-pitch and formant-shifted voice preset")
    );
    assert_eq!(ikemen_profile.mode, VoiceTuningMode::Manual);
    assert_eq!(ikemen_profile.params.pitch_semitones, -2.0);
    assert_eq!(ikemen_profile.params.formant_shift_st, -2.0);
    assert_eq!(ikemen_profile.params.stereo_width_pct, 100.0);
    assert_eq!(ikemen_profile.params.mix_pct, 100.0);
    assert_eq!(ikemen_profile.target_f0_hz, None);
    ikemen_profile.validate().unwrap();

    let ikemen_toml = ikemen_profile.to_toml_string().unwrap();
    let ikemen_roundtrip = VoiceProfileConfig::from_toml_str(&ikemen_toml).unwrap();
    ikemen_roundtrip.validate().unwrap();
    assert_eq!(ikemen_roundtrip, ikemen_profile);

    let applied_ikemen =
        edit::apply_voice_profile_to_config(&vc_graph_config(), &ikemen_profile).unwrap();
    assert_eq!(
        applied_ikemen.active_profile.as_deref(),
        Some("ikemen-voice")
    );
    let vc_node_ikemen = applied_ikemen
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::VoiceConversion)
        .unwrap();
    let proc_ikemen = VoiceConversionProcessor::from_params(&vc_node_ikemen.params, 48_000);
    let eff_ikemen = proc_ikemen.effective_params();
    assert_eq!(eff_ikemen.pitch_semitones, -2.0);
    assert_eq!(eff_ikemen.formant_shift_st, -2.0);
    assert_eq!(eff_ikemen.stereo_width_pct, 100.0);
    assert_eq!(eff_ikemen.mix_pct, 100.0);

    // 2. IkemenSampled (Sampled, target_f0_hz = 110.0)
    let sampled = BuiltInVoicePreset::IkemenSampled;
    assert_eq!(sampled.default_target_f0_hz(), Some(110.0));
    let sampled_profile = sampled.to_profile_config();
    assert_eq!(sampled_profile.id, "ikemen-sampled");
    assert_eq!(sampled_profile.name, "イケボ (男声化)");
    assert_eq!(
        sampled_profile.description.as_deref(),
        Some("Ikemen Sampled: target-F0 calibrated male-shift voice preset")
    );
    assert_eq!(sampled_profile.mode, VoiceTuningMode::Sampled);
    assert_eq!(sampled_profile.params.pitch_semitones, 0.0);
    assert_eq!(sampled_profile.params.formant_shift_st, -2.5);
    assert_eq!(sampled_profile.params.stereo_width_pct, 100.0);
    assert_eq!(sampled_profile.params.mix_pct, 100.0);
    assert_eq!(sampled_profile.target_f0_hz, Some(110.0));
    sampled_profile.validate().unwrap();

    let sampled_toml = sampled_profile.to_toml_string().unwrap();
    let sampled_roundtrip = VoiceProfileConfig::from_toml_str(&sampled_toml).unwrap();
    sampled_roundtrip.validate().unwrap();
    assert_eq!(sampled_roundtrip, sampled_profile);

    let custom_sampled =
        edit::create_voice_profile_from_preset(sampled, Some("custom-ikemen"), Some("My Ikemen"))
            .unwrap();
    assert_eq!(custom_sampled.id, "custom-ikemen");
    assert_eq!(custom_sampled.name, "My Ikemen");
    assert_eq!(custom_sampled.mode, VoiceTuningMode::Sampled);
    assert_eq!(custom_sampled.target_f0_hz, Some(110.0));
    assert_eq!(custom_sampled.params, sampled_profile.params);
    assert!(edit::create_voice_profile_from_preset(sampled, Some("../bad"), None).is_err());

    // Pre-calibration: baseline_f0_hz is absent -> effective pitch_semitones remains 0.0
    let applied_sampled =
        edit::apply_voice_profile_to_config(&vc_graph_config(), &sampled_profile).unwrap();
    assert_eq!(
        applied_sampled.active_profile.as_deref(),
        Some("ikemen-sampled")
    );
    let vc_node_sampled = applied_sampled
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::VoiceConversion)
        .unwrap();
    let proc_uncal = VoiceConversionProcessor::from_params(&vc_node_sampled.params, 48_000);
    let eff_uncal = proc_uncal.effective_params();
    assert_eq!(eff_uncal.pitch_semitones, 0.0);
    assert_eq!(eff_uncal.formant_shift_st, -2.5);

    // Post-calibration: attach baseline 220.0 Hz with target_f0_hz = None (preserves Some(110.0))
    let calibrated = edit::set_voice_profile_baseline(
        &sampled_profile,
        SpeakerBaseline {
            f0_median_hz: 220.0,
            f0_iqr_hz: 10.0,
            formant_ratios: [1.0, 1.0, 1.0],
            sample_duration_ms: 3000,
        },
        None,
    )
    .unwrap();
    assert_eq!(calibrated.target_f0_hz, Some(110.0));

    let applied_cal = edit::apply_voice_profile_to_config(&vc_graph_config(), &calibrated).unwrap();
    let vc_node_cal = applied_cal
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|n| n.kind == GraphNodeKind::VoiceConversion)
        .unwrap();
    let proc_cal = VoiceConversionProcessor::from_params(&vc_node_cal.params, 48_000);
    let eff_cal = proc_cal.effective_params();
    assert!((eff_cal.pitch_semitones - (-12.0)).abs() < 1e-4);
    assert_eq!(eff_cal.formant_shift_st, -2.5);
}
