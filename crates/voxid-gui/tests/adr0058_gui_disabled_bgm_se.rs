//! Integration tests for ADR 0058: disabling BGM deck and SE pads/shortcuts in GUI
//! when no matching enabled `BgmDeck` or `SeQueue` input is configured
//! (docs/adr/0058-disable-bgm-se-when-no-matching-input.md).

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext as _;
use voxid::config::{
    BgmTransitionMode, InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig,
    VoxidConfig,
};
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0058-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_empty_inputs_config() -> VoxidConfig {
    VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        se_queues: vec![SeQueueConfig {
            id: "se-1".to_string(),
            name: "SE 1".to_string(),
            max_queue_len: 8,
        }],
        se_buttons: vec![SeButtonConfig {
            id: "btn-1".to_string(),
            label: "One".to_string(),
            queue_id: "se-1".to_string(),
            asset_path: "se1.wav".to_string(),
            shortcut: Some("F1".to_string()),
        }],
        ..VoxidConfig::default()
    }
}

fn make_disabled_bgm_deck_config() -> VoxidConfig {
    let mut cfg = make_empty_inputs_config();
    deck_support::add_bgm_track(&mut cfg, "bgm-1", "BGM 1", "bgm1.wav");
    cfg.inputs[0].enabled = false;
    cfg
}

fn make_enabled_bgm_deck_config() -> VoxidConfig {
    let mut cfg = make_disabled_bgm_deck_config();
    cfg.inputs[0].enabled = true;
    cfg
}

fn make_partial_se_config() -> VoxidConfig {
    let mut cfg = VoxidConfig {
        outputs: vec![OutputDevice::new("main", "Main")],
        ..VoxidConfig::default()
    };

    let mut se1_in = InputDevice::new("se-1", "SE 1");
    se1_in.source_kind = InputSourceKind::SeQueue;
    se1_in.enabled = true;

    let mut se2_in = InputDevice::new("se-2", "SE 2");
    se2_in.source_kind = InputSourceKind::SeQueue;
    se2_in.enabled = false;

    cfg.inputs = vec![se1_in, se2_in];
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

#[gpui::test]
fn adr0058_i1_a1_bgm_deck_disabled_when_no_enabled_deck_input(cx: &mut gpui::TestAppContext) {
    // 1. Empty inputs: BGM deck disabled with reason message, operations suppressed.
    let dir_empty = temp_dir("bgm-empty");
    let cfg_path_empty = dir_empty.join("config.toml");
    deck_support::save_files(&cfg_path_empty, &make_empty_inputs_config());

    let app_empty = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            ctx,
            cfg_path_empty.clone(),
            dir_empty.join("run"),
        )
    });

    app_empty.update(cx, |this, _| {
        assert!(!this.is_bgm_deck_enabled());
        assert_eq!(
            this.bgm_deck_disabled_reason(),
            Some("Add a BGM Deck input to enable BGM Deck")
        );

        let initial_mode = this.desired_config.bgm_deck.transition_mode;
        let initial_fade = this.desired_config.bgm_deck.fade_seconds;

        this.bgm_play();
        assert!(!this.deck_playback().is_bgm_playing());

        this.bgm_switch_track("bgm-1");
        assert!(!this.deck_playback().is_bgm_playing());
        assert_eq!(this.deck().selected_bgm_track(), None);

        let other_mode = match initial_mode {
            BgmTransitionMode::Fade => BgmTransitionMode::Instant,
            BgmTransitionMode::Instant => BgmTransitionMode::Fade,
        };
        this.bgm_set_transition_mode(other_mode);
        assert_eq!(this.desired_config.bgm_deck.transition_mode, initial_mode);

        this.bgm_set_fade_seconds(initial_fade + 1.0);
        assert!((this.desired_config.bgm_deck.fade_seconds - initial_fade).abs() < 1e-6);

        this.bgm_stop();
        assert!(!this.deck_playback().is_bgm_playing());
    });

    // 2. Disabled BgmDeck input: still disabled.
    let dir_dis = temp_dir("bgm-disabled");
    let cfg_path_dis = dir_dis.join("config.toml");
    deck_support::save_files(&cfg_path_dis, &make_disabled_bgm_deck_config());

    let app_dis = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            ctx,
            cfg_path_dis.clone(),
            dir_dis.join("run"),
        )
    });

    app_dis.update(cx, |this, _| {
        assert!(!this.is_bgm_deck_enabled());
        assert_eq!(
            this.bgm_deck_disabled_reason(),
            Some("Add a BGM Deck input to enable BGM Deck")
        );
        this.bgm_play();
        assert!(!this.deck_playback().is_bgm_playing());
        this.bgm_switch_track("bgm-1");
        assert!(!this.deck_playback().is_bgm_playing());
    });

    // 3. Enabled BgmDeck input: BGM deck enabled and operations succeed.
    let dir_en = temp_dir("bgm-enabled");
    let cfg_path_en = dir_en.join("config.toml");
    deck_support::save_files(&cfg_path_en, &make_enabled_bgm_deck_config());

    let app_en = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            ctx,
            cfg_path_en.clone(),
            dir_en.join("run"),
        )
    });

    app_en.update(cx, |this, _| {
        assert!(this.is_bgm_deck_enabled());
        assert_eq!(this.bgm_deck_disabled_reason(), None);

        this.bgm_switch_track("bgm-1");
        assert!(this.deck_playback().is_bgm_playing());
        assert_eq!(this.deck().selected_bgm_track(), Some("bgm-1"));

        this.bgm_set_transition_mode(BgmTransitionMode::Instant);
        assert_eq!(
            this.desired_config.bgm_deck.transition_mode,
            BgmTransitionMode::Instant
        );

        this.bgm_set_fade_seconds(0.5);
        assert!((this.desired_config.bgm_deck.fade_seconds - 0.5).abs() < 1e-6);

        this.bgm_stop();
        assert!(!this.deck_playback().is_bgm_playing());
        this.finish_loading_audio_for_test();
        this.flush_pending_save().unwrap();
    });

    let saved = deck_support::saved_files(&cfg_path_en);
    assert_eq!(saved.bgm_deck.active_track_id.as_deref(), Some("bgm-1"));
}

#[gpui::test]
fn adr0058_i2_a2_se_pads_and_shortcuts_disabled_when_no_matching_se_queue(
    cx: &mut gpui::TestAppContext,
) {
    // 1. No SeQueue input at all: SE deck disabled, reason message shown, trigger/shortcut suppressed.
    let dir_empty = temp_dir("se-empty");
    let cfg_path_empty = dir_empty.join("config.toml");
    deck_support::save_files(&cfg_path_empty, &make_empty_inputs_config());

    let app_empty = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            ctx,
            cfg_path_empty.clone(),
            dir_empty.join("run"),
        )
    });

    app_empty.update(cx, |this, _| {
        assert!(!this.is_se_deck_enabled());
        assert!(!this.is_se_queue_enabled("se-1"));
        assert_eq!(
            this.se_deck_disabled_reason(),
            Some("Add an SE Queue input to enable SE Pads")
        );
        assert!(!this.trigger_se_button("btn-1"));
        assert!(!this.handle_se_shortcut("F1"));
        this.clear_se_queue("se-1");
        assert!(
            this.last_error.is_none(),
            "unexpected last_error: {:?}",
            this.last_error
        );
    });

    // 2. Partial SeQueue config: se-1 enabled, se-2 disabled.
    let dir_partial = temp_dir("se-partial");
    let cfg_path_partial = dir_partial.join("config.toml");
    deck_support::save_files(&cfg_path_partial, &make_partial_se_config());

    let app_partial = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            ctx,
            cfg_path_partial.clone(),
            dir_partial.join("run"),
        )
    });

    app_partial.update(cx, |this, _| {
        assert!(this.is_se_deck_enabled());
        assert_eq!(this.se_deck_disabled_reason(), None);
        assert!(this.is_se_queue_enabled("se-1"));
        assert!(!this.is_se_queue_enabled("se-2"));

        assert!(this.trigger_se_button("btn-1"));
        assert!(this.handle_se_shortcut("F1"));
        this.clear_se_queue("se-1");

        assert!(!this.trigger_se_button("btn-2"));
        assert!(!this.handle_se_shortcut("F2"));
        this.clear_se_queue("se-2");
        assert!(
            this.last_error.is_none(),
            "unexpected last_error: {:?}",
            this.last_error
        );
    });
}
