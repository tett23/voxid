//! GUI bottom BGM deck, SE shortcut dispatch, and large-scale compact SE UI tests (ADR 0041).

mod deck_support;

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext as _;
use voxid::config::{
    BgmTransitionMode, InputDevice, InputSourceKind, OutputDevice, SeButtonConfig, SeQueueConfig,
    VoxidConfig,
};
use voxid_gui::app::{SE_COMPACT_LIST_THRESHOLD, SE_PAGE_SIZE, VoxidApp};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0041-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_bgm_se_config(num_se_buttons: usize) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();

    let mut se_in = InputDevice::new("q-main", "SE Main");
    se_in.source_kind = InputSourceKind::SeQueue;

    cfg.inputs = vec![se_in];
    deck_support::add_bgm_track(&mut cfg, "bgm-1", "BGM 1", "bgm1.wav");
    deck_support::add_bgm_track(&mut cfg, "bgm-2", "BGM 2", "bgm2.wav");
    cfg.outputs = vec![OutputDevice::new("main", "Main")];
    cfg.se_queues = vec![SeQueueConfig {
        id: "q-main".to_string(),
        name: "Main SE".to_string(),
        max_queue_len: 16,
    }];
    cfg.se_buttons = (0..num_se_buttons)
        .map(|i| SeButtonConfig {
            id: format!("se-{i:03}"),
            label: format!("SFX {i:03}"),
            queue_id: "q-main".to_string(),
            asset_path: format!("sfx_{i:03}.wav"),
            shortcut: if i == 0 { Some("f1".to_string()) } else { None },
        })
        .collect();
    cfg
}

#[gpui::test]
fn adr0041_i3_a3_gui_bgm_deck_and_se_shortcut_dispatch(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("deck");
    let cfg_path = dir.join("config.toml");
    let rt_dir = dir.join("run");
    deck_support::save_files(&cfg_path, &sample_bgm_se_config(4));

    let app = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(ctx, cfg_path.clone(), rt_dir.clone())
    });

    app.update(cx, |this, _| {
        assert_eq!(this.bgm_tracks().len(), 2);
        assert!(!this.is_se_compact_mode());

        // BGM deck operations
        this.bgm_switch_track("bgm-2");
        assert!(this.deck_playback().is_bgm_playing());
        assert_eq!(this.deck().selected_bgm_track(), Some("bgm-2"));

        this.bgm_set_transition_mode(BgmTransitionMode::Instant);
        assert_eq!(
            this.desired_config.bgm_deck.transition_mode,
            BgmTransitionMode::Instant
        );

        this.bgm_set_fade_seconds(0.0);
        assert!((this.desired_config.bgm_deck.fade_seconds - 0.1).abs() < 1e-6);

        this.bgm_stop();
        assert!(!this.deck_playback().is_bgm_playing());

        this.bgm_play();
        assert!(this.deck_playback().is_bgm_playing());

        // SE button & shortcut dispatch
        assert!(this.trigger_se_button("se-001"));
        assert!(this.handle_se_shortcut("F1"));
        assert!(!this.handle_se_shortcut("unknown-key"));

        let statuses = this.se_queue_statuses();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].queue_id, "q-main");

        this.clear_se_queue("q-main");

        this.finish_loading_audio_for_test();
        this.flush_pending_save().unwrap();
    });

    let saved = deck_support::saved_files(&cfg_path);
    assert_eq!(saved.bgm_deck.active_track_id.as_deref(), Some("bgm-2"));
    assert_eq!(saved.bgm_deck.transition_mode, BgmTransitionMode::Instant);
    assert!((saved.bgm_deck.fade_seconds - 0.1).abs() < 1e-6);

    // Large-scale SE pad (> 32 buttons) switches to compact paged mode + search
    let large_dir = temp_dir("large-se");
    let large_cfg_path = large_dir.join("config.toml");
    let large_rt_dir = large_dir.join("run");
    deck_support::save_files(&large_cfg_path, &sample_bgm_se_config(120));

    let large_app = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(ctx, large_cfg_path, large_rt_dir)
    });

    large_app.update(cx, |this, _| {
        assert_eq!(SE_COMPACT_LIST_THRESHOLD, 32);
        assert!(this.is_se_compact_mode());

        let (page0, page, total_pages) = this.visible_se_buttons();
        assert_eq!(page, 0);
        assert_eq!(total_pages, 120usize.div_ceil(SE_PAGE_SIZE));
        assert_eq!(page0.len(), SE_PAGE_SIZE);

        this.deck_mut_for_test().type_se_search_text("se-099");
        let (filtered, _, filtered_pages) = this.visible_se_buttons();
        assert_eq!(filtered_pages, 1);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "se-099");
    });
}
