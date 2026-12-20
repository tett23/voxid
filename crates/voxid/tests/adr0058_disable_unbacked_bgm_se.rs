//! Integration tests for ADR 0058: rejecting BGM/SE commands when no matching enabled
//! `LoopAudio` or `SeQueue` input is configured (docs/adr/0058-disable-bgm-se-when-no-matching-input.md).

use voxid::config::{
    AudioFileSourceConfig, BgmTransitionMode, InputDevice, InputSourceKind, OutputDevice,
    SeButtonConfig, SeQueueConfig, VoxidConfig,
};
use voxid::engine::{AudioEngineRuntime, EngineError, IpcRequest, IpcResponse, RuntimeMode};

fn make_empty_config() -> VoxidConfig {
    VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        ..VoxidConfig::default()
    }
}

fn make_disabled_inputs_config() -> VoxidConfig {
    let mut cfg = make_empty_config();

    let mut bgm = InputDevice::new("bgm-1", "BGM 1");
    bgm.source_kind = InputSourceKind::LoopAudio;
    bgm.enabled = false;
    bgm.audio_file = Some(AudioFileSourceConfig {
        path: "bgm1.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });

    let mut se_in = InputDevice::new("se-1", "SE 1");
    se_in.source_kind = InputSourceKind::SeQueue;
    se_in.enabled = false;

    cfg.inputs = vec![bgm, se_in];
    cfg.se_queues = vec![SeQueueConfig {
        id: "se-1".to_string(),
        name: "SE 1".to_string(),
        max_queue_len: 8,
    }];
    cfg.se_buttons = vec![SeButtonConfig {
        id: "btn-1".to_string(),
        label: "One".to_string(),
        queue_id: "se-1".to_string(),
        asset_path: "se1.wav".to_string(),
        shortcut: Some("F1".to_string()),
    }];
    cfg
}

fn make_partial_se_config() -> VoxidConfig {
    let mut cfg = make_empty_config();

    let mut bgm = InputDevice::new("bgm-1", "BGM 1");
    bgm.source_kind = InputSourceKind::LoopAudio;
    bgm.enabled = true;
    bgm.audio_file = Some(AudioFileSourceConfig {
        path: "bgm1.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });

    let mut se1_in = InputDevice::new("se-1", "SE 1");
    se1_in.source_kind = InputSourceKind::SeQueue;
    se1_in.enabled = true;

    let mut se2_in = InputDevice::new("se-2", "SE 2");
    se2_in.source_kind = InputSourceKind::SeQueue;
    se2_in.enabled = false;

    cfg.inputs = vec![bgm, se1_in, se2_in];
    cfg.se_queues = vec![
        SeQueueConfig {
            id: "se-1".to_string(),
            name: "SE 1".to_string(),
            max_queue_len: 8,
        },
        SeQueueConfig {
            id: "se-2".to_string(),
            name: "SE 2".to_string(),
            max_queue_len: 8,
        },
    ];
    cfg.se_buttons = vec![
        SeButtonConfig {
            id: "btn-1".to_string(),
            label: "One".to_string(),
            queue_id: "se-1".to_string(),
            asset_path: "se1.wav".to_string(),
            shortcut: Some("F1".to_string()),
        },
        SeButtonConfig {
            id: "btn-2".to_string(),
            label: "Two".to_string(),
            queue_id: "se-2".to_string(),
            asset_path: "se2.wav".to_string(),
            shortcut: Some("F2".to_string()),
        },
    ];
    cfg
}

fn assert_invalid_config(res: Result<(), EngineError>, ctx: &str) {
    assert!(
        matches!(res, Err(EngineError::InvalidConfig(_))),
        "{ctx}: expected EngineError::InvalidConfig, got {res:?}"
    );
}

fn assert_ipc_error(resp: Option<IpcResponse>, ctx: &str) {
    assert!(
        matches!(resp, Some(IpcResponse::Error { .. })),
        "{ctx}: expected IpcResponse::Error, got {resp:?}"
    );
}

#[test]
fn adr0058_i1_i2_a3_ipc_and_bridge_reject_bgm_se_without_matching_input() {
    // 1. Empty inputs: all BGM & SE mutating operations must be rejected; se_queue_status remains readable.
    let mut rt_empty =
        AudioEngineRuntime::new_in_process(make_empty_config(), RuntimeMode::HeadlessDaemon)
            .unwrap();

    assert_invalid_config(
        rt_empty.bgm_play(None, Some(BgmTransitionMode::Instant), None),
        "empty bgm_play",
    );
    assert_invalid_config(
        rt_empty.bgm_stop(Some(BgmTransitionMode::Instant), None),
        "empty bgm_stop",
    );
    assert_invalid_config(
        rt_empty.bgm_switch("bgm-1", Some(BgmTransitionMode::Instant), None),
        "empty bgm_switch",
    );
    assert_invalid_config(rt_empty.bgm_set_fade(1.5), "empty bgm_set_fade");
    assert_invalid_config(rt_empty.se_enqueue("se-1", "btn-1"), "empty se_enqueue");
    assert_invalid_config(rt_empty.se_clear_queue("se-1"), "empty se_clear_queue");
    assert!(rt_empty.se_queue_status(None).unwrap().is_empty());

    assert_ipc_error(
        rt_empty.handle_bgm_se_ipc_request(&IpcRequest::BgmPlay {
            track_id: None,
            mode: None,
            fade_seconds: None,
        }),
        "empty IPC BgmPlay",
    );
    assert_ipc_error(
        rt_empty.handle_bgm_se_ipc_request(&IpcRequest::BgmStop {
            mode: None,
            fade_seconds: None,
        }),
        "empty IPC BgmStop",
    );
    assert_ipc_error(
        rt_empty.handle_bgm_se_ipc_request(&IpcRequest::BgmSwitch {
            track_id: "bgm-1".to_string(),
            mode: None,
            fade_seconds: None,
        }),
        "empty IPC BgmSwitch",
    );
    assert_ipc_error(
        rt_empty.handle_bgm_se_ipc_request(&IpcRequest::BgmSetFade { fade_seconds: 1.0 }),
        "empty IPC BgmSetFade",
    );
    assert_ipc_error(
        rt_empty.handle_bgm_se_ipc_request(&IpcRequest::SeEnqueue {
            queue_id: "se-1".to_string(),
            button_or_asset_id: "btn-1".to_string(),
        }),
        "empty IPC SeEnqueue",
    );
    assert_ipc_error(
        rt_empty.handle_bgm_se_ipc_request(&IpcRequest::SeClearQueue {
            queue_id: "se-1".to_string(),
        }),
        "empty IPC SeClearQueue",
    );
    assert!(matches!(
        rt_empty.handle_bgm_se_ipc_request(&IpcRequest::SeQueueStatus { queue_id: None }),
        Some(IpcResponse::SeQueueStatus(entries)) if entries.is_empty()
    ));

    // 2. Disabled LoopAudio & SeQueue inputs: still rejected.
    let mut rt_disabled = AudioEngineRuntime::new_in_process(
        make_disabled_inputs_config(),
        RuntimeMode::HeadlessDaemon,
    )
    .unwrap();

    assert_invalid_config(
        rt_disabled.bgm_play(Some("bgm-1"), None, None),
        "disabled bgm_play",
    );
    assert_invalid_config(rt_disabled.bgm_stop(None, None), "disabled bgm_stop");
    assert_invalid_config(
        rt_disabled.bgm_switch("bgm-1", None, None),
        "disabled bgm_switch",
    );
    assert_invalid_config(rt_disabled.bgm_set_fade(2.0), "disabled bgm_set_fade");
    assert_invalid_config(
        rt_disabled.se_enqueue("se-1", "btn-1"),
        "disabled se_enqueue",
    );
    assert_invalid_config(
        rt_disabled.se_clear_queue("se-1"),
        "disabled se_clear_queue",
    );

    // 3. Partial SE config: se-1 is enabled, se-2 is disabled; bgm-1 is enabled.
    let mut rt_partial =
        AudioEngineRuntime::new_in_process(make_partial_se_config(), RuntimeMode::HeadlessDaemon)
            .unwrap();

    rt_partial
        .bgm_play(Some("bgm-1"), Some(BgmTransitionMode::Instant), None)
        .unwrap();
    rt_partial.se_enqueue("se-1", "btn-1").unwrap();
    rt_partial.se_clear_queue("se-1").unwrap();

    assert_invalid_config(
        rt_partial.se_enqueue("se-2", "btn-2"),
        "disabled se-2 se_enqueue",
    );
    assert_invalid_config(
        rt_partial.se_clear_queue("se-2"),
        "disabled se-2 se_clear_queue",
    );
    assert_ipc_error(
        rt_partial.handle_bgm_se_ipc_request(&IpcRequest::SeEnqueue {
            queue_id: "se-2".to_string(),
            button_or_asset_id: "btn-2".to_string(),
        }),
        "disabled se-2 IPC SeEnqueue",
    );
    assert_ipc_error(
        rt_partial.handle_bgm_se_ipc_request(&IpcRequest::SeClearQueue {
            queue_id: "se-2".to_string(),
        }),
        "disabled se-2 IPC SeClearQueue",
    );
}
