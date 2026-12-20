//! GUI bottom BGM deck, SE shortcut dispatch, and large-scale compact SE UI tests (ADR 0041).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext as _;
use voxid::config::{
    AudioFileSourceConfig, BgmTransitionMode, InputDevice, InputSourceKind, OutputDevice,
    SeButtonConfig, SeQueueConfig, VoxidConfig,
};
use voxid::fs::{load_config, save_config};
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

    let mut bgm1 = InputDevice::new("bgm-1", "BGM 1");
    bgm1.source_kind = InputSourceKind::LoopAudio;
    bgm1.audio_file = Some(AudioFileSourceConfig {
        path: "bgm1.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });
    let mut bgm2 = InputDevice::new("bgm-2", "BGM 2");
    bgm2.source_kind = InputSourceKind::LoopAudio;
    bgm2.audio_file = Some(AudioFileSourceConfig {
        path: "bgm2.wav".to_string(),
        auto_play: false,
        role: voxid::config::LoopAudioRole::Bgm,
    });
    let mut se_in = InputDevice::new("q-main", "SE Main");
    se_in.source_kind = InputSourceKind::SeQueue;

    cfg.inputs = vec![bgm1, bgm2, se_in];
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
    save_config(&cfg_path, &sample_bgm_se_config(4)).unwrap();

    let app = cx.new(|ctx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(ctx, cfg_path.clone(), rt_dir.clone())
    });

    app.update(cx, |this, _| {
        assert_eq!(this.bgm_tracks().len(), 2);
        assert!(!this.is_se_compact_mode());

        // BGM deck operations
        this.bgm_switch_track("bgm-2");
        assert!(this.bgm_playing);
        assert_eq!(this.bgm_selected_track_id.as_deref(), Some("bgm-2"));

        this.bgm_set_transition_mode(BgmTransitionMode::Instant);
        assert_eq!(this.bgm_transition_mode, BgmTransitionMode::Instant);

        this.bgm_set_fade_seconds(0.0);
        assert!((this.bgm_fade_seconds - 0.1).abs() < 1e-6);

        this.bgm_stop();
        assert!(!this.bgm_playing);

        this.bgm_play();
        assert!(this.bgm_playing);

        // SE button & shortcut dispatch
        assert!(this.trigger_se_button("se-001"));
        assert!(this.handle_se_shortcut("F1"));
        assert!(!this.handle_se_shortcut("unknown-key"));

        let statuses = this.se_queue_statuses();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].queue_id, "q-main");

        this.clear_se_queue("q-main");

        this.flush_pending_save().unwrap();
    });

    let saved = load_config(&cfg_path).unwrap().unwrap();
    assert_eq!(saved.bgm_deck.active_track_id.as_deref(), Some("bgm-2"));
    assert_eq!(saved.bgm_deck.transition_mode, BgmTransitionMode::Instant);
    assert!((saved.bgm_deck.fade_seconds - 0.1).abs() < 1e-6);

    // Large-scale SE pad (> 32 buttons) switches to compact paged mode + search
    let large_dir = temp_dir("large-se");
    let large_cfg_path = large_dir.join("config.toml");
    let large_rt_dir = large_dir.join("run");
    save_config(&large_cfg_path, &sample_bgm_se_config(120)).unwrap();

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

        this.se_search_query = "se-099".to_string();
        let (filtered, _, filtered_pages) = this.visible_se_buttons();
        assert_eq!(filtered_pages, 1);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "se-099");
    });
}
