//! Integration tests for root ADR 0215 as amended by root ADR 0223: `edit::remove_track` clears
//! a matching `bgm_deck.active_track_id` and keeps the deck input with its routes, while
//! `edit::remove_device` removes related references and rejects missing or output-only IDs.

use voxid::config::{
    AudioGraphConfig, AudioTrackConfig, ChannelGroup, DuckingTarget, GraphNodeKind, GroupKind,
    InputDevice, InputSourceKind, MixerSend, OutputDevice, RecordingTarget, SendTap,
    SidechainDuckingConfig, VoxidConfig,
};
use voxid::edit::{self, DeviceKind, EditError, TrackDeck};

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    let line1 = InputDevice::new("line-1", "Line One");
    let line2 = InputDevice::new("line-2", "Line Two");
    let mic = InputDevice::new("mic-1", "Mic");
    let main = OutputDevice::new("main", "Main");
    cfg.inputs = vec![line1, line2, mic];
    cfg.outputs = vec![main];
    cfg.input_order = vec![
        "line-1".to_string(),
        "line-2".to_string(),
        "mic-1".to_string(),
    ];
    cfg.sends = vec![
        MixerSend {
            input_id: "line-1".to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        },
        MixerSend {
            input_id: "line-2".to_string(),
            output_id: "main".to_string(),
            level_db: 0.0,
            tap: SendTap::PostFader,
            enabled: true,
        },
    ];
    cfg.ducking = vec![
        SidechainDuckingConfig {
            id: "duck-line1".to_string(),
            enabled: true,
            trigger_source_id: "mic-1".to_string(),
            target_id: DuckingTarget::Input("line-1".to_string()),
            threshold_db: -24.0,
            range_db: -12.0,
            ratio: 4.0,
            attack_ms: 10.0,
            hold_ms: 50.0,
            release_ms: 200.0,
        },
        SidechainDuckingConfig {
            id: "duck-line2".to_string(),
            enabled: true,
            trigger_source_id: "mic-1".to_string(),
            target_id: DuckingTarget::Input("line-2".to_string()),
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
        member_ids: vec!["line-1".to_string(), "line-2".to_string()],
        enabled: true,
        gain_db: 0.0,
        mute: false,
        solo: false,
        monitor: false,
        collapsed: false,
    }];
    cfg.recording.target = RecordingTarget::Input {
        id: "line-1".to_string(),
    };
    cfg.graph = Some(AudioGraphConfig::from_legacy_sends(&cfg));
    cfg
}

#[test]
fn adr0215_i1_edit_remove_device_clears_references_and_rejects_missing() {
    let cfg = sample_config();

    // Removing one input leaves the other alone.
    let removed_other = edit::remove_device(&cfg, Some(DeviceKind::Input), "line-2").unwrap();
    assert!(!removed_other.inputs.iter().any(|d| d.id == "line-2"));
    assert!(removed_other.inputs.iter().any(|d| d.id == "line-1"));
    assert!(!removed_other.input_order.iter().any(|id| id == "line-2"));
    assert!(!removed_other.sends.iter().any(|s| s.input_id == "line-2"));
    assert!(
        !removed_other
            .ducking
            .iter()
            .any(|r| r.target_id == DuckingTarget::Input("line-2".to_string()))
    );
    assert!(
        !removed_other.groups[0]
            .member_ids
            .iter()
            .any(|m| m == "line-2")
    );
    assert!(
        removed_other.groups[0]
            .member_ids
            .iter()
            .any(|m| m == "line-1")
    );

    // Removing an input clears all related references.
    let removed_first = edit::remove_device(&cfg, Some(DeviceKind::Input), "line-1").unwrap();
    assert!(!removed_first.inputs.iter().any(|d| d.id == "line-1"));
    assert!(!removed_first.input_order.iter().any(|id| id == "line-1"));
    assert!(!removed_first.sends.iter().any(|s| s.input_id == "line-1"));
    assert!(
        !removed_first
            .ducking
            .iter()
            .any(|r| r.target_id == DuckingTarget::Input("line-1".to_string()))
    );
    assert!(
        !removed_first
            .graph
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|n| n.kind == GraphNodeKind::Input && n.device_id.as_deref() == Some("line-1"))
    );
    assert_eq!(
        removed_first.recording.target,
        RecordingTarget::MonitorOutput
    );
    assert!(
        !removed_first.groups[0]
            .member_ids
            .iter()
            .any(|m| m == "line-1")
    );
    assert!(
        removed_first.groups[0]
            .member_ids
            .iter()
            .any(|m| m == "line-2")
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
    let err_empty = edit::remove_device(&VoxidConfig::default(), Some(DeviceKind::Input), "line-1")
        .expect_err("must reject");
    assert_eq!(
        err_empty,
        EditError::DeviceNotFound {
            kind: Some(DeviceKind::Input),
            id: "line-1".to_string(),
        }
    );
}

#[test]
fn adr0215_i1_a1_remove_track_clears_only_the_matching_active_track() {
    let mut cfg = sample_config();
    let mut deck = InputDevice::new("bgm-deck", "BGM Deck");
    deck.source_kind = InputSourceKind::BgmDeck;
    cfg.inputs.push(deck);
    cfg.sends.push(MixerSend {
        input_id: "bgm-deck".to_string(),
        output_id: "main".to_string(),
        level_db: 0.0,
        tap: SendTap::PostFader,
        enabled: true,
    });
    cfg.bgm_deck.tracks = ["bgm-1", "bgm-2"]
        .map(|id| AudioTrackConfig {
            playback_mode: Default::default(),
            id: id.to_string(),
            name: id.to_string(),
            path: format!("{id}.wav"),
        })
        .to_vec();
    cfg.bgm_deck.active_track_id = Some("bgm-1".to_string());
    let cfg = cfg.normalized();

    let other = edit::remove_track(&cfg, TrackDeck::Bgm, "bgm-2").unwrap();
    assert_eq!(other.bgm_deck.active_track_id.as_deref(), Some("bgm-1"));
    let active = edit::remove_track(&cfg, TrackDeck::Bgm, "bgm-1").unwrap();
    assert_eq!(active.bgm_deck.active_track_id, None);
    assert_eq!(active.bgm_deck.tracks[0].id, "bgm-2");
    for next in [&other, &active] {
        assert_eq!(next.inputs, cfg.inputs);
        assert_eq!(next.sends, cfg.sends);
    }
    assert_eq!(
        edit::remove_track(&cfg, TrackDeck::Bgm, "line-1"),
        Err(EditError::TrackNotFound {
            id: "line-1".to_string()
        })
    );
}
