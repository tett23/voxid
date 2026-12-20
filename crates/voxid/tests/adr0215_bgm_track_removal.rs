//! Integration tests for root ADR 0215: `edit::remove_device` clears matching
//! `bgm_deck.active_track_id`, removes related references, and rejects missing or output-only IDs.

use voxid::config::{
    AudioFileSourceConfig, AudioGraphConfig, ChannelGroup, DuckingTarget, GraphNodeKind, GroupKind,
    InputDevice, InputSourceKind, LoopAudioRole, MixerSend, OutputDevice, RecordingTarget, SendTap,
    SidechainDuckingConfig, VoxidConfig,
};
use voxid::edit::{self, DeviceKind, EditError};

fn make_bgm_input(id: &str, name: &str, path: &str) -> InputDevice {
    let mut dev = InputDevice::new(id, name);
    dev.source_kind = InputSourceKind::LoopAudio;
    dev.audio_file = Some(AudioFileSourceConfig {
        path: path.to_string(),
        auto_play: false,
        role: LoopAudioRole::Bgm,
    });
    dev
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let bgm1 = make_bgm_input("bgm-1", "BGM One", "bgm1.wav");
    let bgm2 = make_bgm_input("bgm-2", "BGM Two", "bgm2.wav");
    let mic = InputDevice::new("mic-1", "Mic");
    let main = OutputDevice::new("main", "Main");
    cfg.inputs = vec![bgm1, bgm2, mic];
    cfg.outputs = vec![main];
    cfg.input_order = vec![
        "bgm-1".to_string(),
        "bgm-2".to_string(),
        "mic-1".to_string(),
    ];
    cfg.sends = vec![
        MixerSend {
            input_id: "bgm-1".to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        },
        MixerSend {
            input_id: "bgm-2".to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        },
    ];
    cfg.ducking = vec![
        SidechainDuckingConfig {
            id: "duck-bgm1".to_string(),
            enabled: true,
            trigger_source_id: "mic-1".to_string(),
            target_id: DuckingTarget::Input("bgm-1".to_string()),
            threshold_db: -24.0,
            range_db: -12.0,
            ratio: 4.0,
            attack_ms: 10.0,
            hold_ms: 50.0,
            release_ms: 200.0,
        },
        SidechainDuckingConfig {
            id: "duck-bgm2".to_string(),
            enabled: true,
            trigger_source_id: "mic-1".to_string(),
            target_id: DuckingTarget::Input("bgm-2".to_string()),
            threshold_db: -24.0,
            range_db: -12.0,
            ratio: 4.0,
            attack_ms: 10.0,
            hold_ms: 50.0,
            release_ms: 200.0,
        },
    ];
    cfg.groups = vec![ChannelGroup {
        id: "grp-1".to_string(),
        name: "Music".to_string(),
        kind: GroupKind::Dca,
        member_ids: vec!["bgm-1".to_string(), "bgm-2".to_string()],
        enabled: true,
        gain_db: 0.0,
        mute: false,
        solo: false,
        monitor: false,
        collapsed: false,
    }];
    cfg.recording.target = RecordingTarget::Input {
        id: "bgm-1".to_string(),
    };
    cfg.bgm_deck.active_track_id = Some("bgm-1".to_string());
    cfg.graph = Some(AudioGraphConfig::from_legacy_sends(&cfg));
    cfg
}

#[test]
fn adr0215_i1_a1_edit_remove_device_clears_matching_active_bgm_track_and_rejects_missing() {
    let cfg = sample_config();

    // Removing a different BGM track preserves bgm_deck.active_track_id.
    let removed_other = edit::remove_device(&cfg, Some(DeviceKind::Input), "bgm-2").unwrap();
    assert_eq!(
        removed_other.bgm_deck.active_track_id.as_deref(),
        Some("bgm-1")
    );
    assert!(!removed_other.inputs.iter().any(|d| d.id == "bgm-2"));
    assert!(removed_other.inputs.iter().any(|d| d.id == "bgm-1"));
    assert!(!removed_other.input_order.iter().any(|id| id == "bgm-2"));
    assert!(!removed_other.sends.iter().any(|s| s.input_id == "bgm-2"));
    assert!(
        !removed_other
            .ducking
            .iter()
            .any(|r| r.target_id == DuckingTarget::Input("bgm-2".to_string()))
    );
    assert!(
        !removed_other.groups[0]
            .member_ids
            .iter()
            .any(|m| m == "bgm-2")
    );
    assert!(
        removed_other.groups[0]
            .member_ids
            .iter()
            .any(|m| m == "bgm-1")
    );

    // Removing the active BGM track clears bgm_deck.active_track_id and all related references.
    let removed_active = edit::remove_device(&cfg, Some(DeviceKind::Input), "bgm-1").unwrap();
    assert_eq!(removed_active.bgm_deck.active_track_id, None);
    assert!(!removed_active.inputs.iter().any(|d| d.id == "bgm-1"));
    assert!(!removed_active.input_order.iter().any(|id| id == "bgm-1"));
    assert!(!removed_active.sends.iter().any(|s| s.input_id == "bgm-1"));
    assert!(
        !removed_active
            .ducking
            .iter()
            .any(|r| r.target_id == DuckingTarget::Input("bgm-1".to_string()))
    );
    assert!(
        !removed_active
            .graph
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|n| n.kind == GraphNodeKind::Input && n.device_id.as_deref() == Some("bgm-1"))
    );
    assert_eq!(
        removed_active.recording.target,
        RecordingTarget::MonitorOutput
    );
    assert!(
        !removed_active.groups[0]
            .member_ids
            .iter()
            .any(|m| m == "bgm-1")
    );
    assert!(
        removed_active.groups[0]
            .member_ids
            .iter()
            .any(|m| m == "bgm-2")
    );

    // Missing ID and output-only ID are rejected with EditError::DeviceNotFound.
    let err_missing =
        edit::remove_device(&cfg, Some(DeviceKind::Input), "missing").expect_err("must reject");
    assert_eq!(
        err_missing,
        EditError::DeviceNotFound {
            kind: Some(DeviceKind::Input),
            id: "missing".to_string(),
        }
    );
    let err_output =
        edit::remove_device(&cfg, Some(DeviceKind::Input), "main").expect_err("must reject");
    assert_eq!(
        err_output,
        EditError::DeviceNotFound {
            kind: Some(DeviceKind::Input),
            id: "main".to_string(),
        }
    );
    let err_empty = edit::remove_device(&VoxidConfig::default(), Some(DeviceKind::Input), "bgm-1")
        .expect_err("must reject");
    assert_eq!(
        err_empty,
        EditError::DeviceNotFound {
            kind: Some(DeviceKind::Input),
            id: "bgm-1".to_string(),
        }
    );
}
