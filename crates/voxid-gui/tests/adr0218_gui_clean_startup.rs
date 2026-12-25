#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use voxid::config::WindowBoundsConfig;
use voxid::engine::RuntimeMode;
use voxid::fs as vfs;
use voxid_gui::app::{BridgeEffect, DegradedRecoveryFeedback, VoxidApp};
use voxid_gui::bridge::{GuiEngineBridge, TestDaemon};
use voxid_gui::degraded::DegradedAction;
use voxid_gui::monitor_output::monitor_output_label;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let dir =
        PathBuf::from("/tmp").join(format!("vx218g-{label}-{}-{n}-{nanos}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn adr0218_i1_i3_a3_gui_bridge_clean_startup_autostarts_daemon_without_writing_config() {
    let root = temp_dir("bridge-clean");
    let cfg_path = root.join("missing-parent").join("config.toml");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    // The GUI auto-starts the daemon with `--allow-missing-config` instead of embedding the
    // engine (root ADR 0226 section 1); the in-process test daemon stands in for the child.
    let spawned: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let daemon: Arc<Mutex<Option<TestDaemon>>> = Arc::new(Mutex::new(None));
    let spawned_cb = Arc::clone(&spawned);
    let daemon_cb = Arc::clone(&daemon);
    let mut bridge = GuiEngineBridge::startup_with_spawner(
        cfg_path.clone(),
        rt_dir,
        Duration::from_secs(10),
        move |cfg, rt, config_exists| {
            spawned_cb.lock().unwrap().push(config_exists);
            *daemon_cb.lock().unwrap() = Some(TestDaemon::start(cfg, rt)?);
            Ok(())
        },
    )
    .expect("clean startup should attach to the auto-started daemon");

    assert_eq!(
        *spawned.lock().unwrap(),
        vec![false],
        "must auto-start once and report the missing config.toml"
    );
    assert_eq!(bridge.mode(), RuntimeMode::AttachedClient);
    assert!(
        !cfg_path.exists() && !cfg_path.parent().unwrap().exists(),
        "clean startup must never create config.toml or its parent dir"
    );

    let _ = bridge.shutdown();
    drop(daemon.lock().unwrap().take());
    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn adr0218_i1_i4_a3_gui_app_clean_startup_allows_settings_and_persists_only_on_explicit_save(
    cx: &mut gpui::TestAppContext,
) {
    let root = temp_dir("app-clean");
    let cfg_path = root.join("nested").join("config.toml");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    cx.update(|_window, app| {
        let model = view.read(app);
        let diagnosis = model.current_degraded_diagnosis();
        assert_ne!(diagnosis.headline, "Audio is stopped");
        assert_ne!(
            model.last_error.as_deref(),
            Some("Audio engine bridge is unavailable.")
        );
        assert!(
            !cfg_path.exists(),
            "app startup alone must not create config.toml"
        );
    });

    // Passive window bounds update must stay in memory when config.toml does not exist.
    view.update(cx, |app, _cx| {
        let _ = app.dispatch_effect(BridgeEffect::SetWindowBounds(WindowBoundsConfig {
            x: 120.0,
            y: 80.0,
            width: 1280.0,
            height: 760.0,
            display_uuid: None,
        }));
    });
    cx.update(|_window, app| {
        assert!(
            !cfg_path.exists() && !cfg_path.parent().unwrap().exists(),
            "SetWindowBounds alone must not create config.toml"
        );
        let _ = app;
    });

    // Explicit SaveConfigNow creates parent directories and writes config.toml.
    view.update(cx, |app, _cx| {
        assert!(app.dispatch_effect(BridgeEffect::SaveConfigNow));
    });
    assert!(cfg_path.exists(), "explicit save must write config.toml");
    let loaded = vfs::load_config(&cfg_path)
        .expect("load saved config")
        .expect("saved config exists");
    assert!(loaded.window_bounds.is_some());

    let _ = fs::remove_dir_all(&root);
}

#[gpui::test]
fn adr0218_i5_a3_gui_app_retry_audio_io_recovers_from_none_bridge(cx: &mut gpui::TestAppContext) {
    let root = temp_dir("retry-none");
    let cfg_path = root.join("config.toml");
    let rt_dir = root.join("rt");
    fs::create_dir_all(&rt_dir).unwrap();

    // Write invalid TOML so VoxidApp naturally starts with bridge == None.
    fs::write(&cfg_path, "invalid = [toml\n").unwrap();

    let (view, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path.clone(), rt_dir.clone())
    });

    // 1. Failure path: still invalid TOML -> InProgress then Failed with concrete error.
    view.update(cx, |app, _cx| {
        assert!(
            app.last_error.is_some(),
            "expected startup error for invalid TOML"
        );
        assert!(app.trigger_degraded_action(DegradedAction::RetryAudioIo));
        assert!(
            matches!(
                app.degraded_diagnosis_modal.feedback,
                Some(DegradedRecoveryFeedback::InProgress { .. })
            ),
            "expected InProgress feedback immediately"
        );
        assert!(app.is_bridge_reinit_in_progress());
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let done = view.update(cx, |app, _cx| {
            let _ = app.tick_loading();
            !app.is_bridge_reinit_in_progress()
        });
        if done {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "failure reinit timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|_window, app| {
        let model = view.read(app);
        match &model.degraded_diagnosis_modal.feedback {
            Some(DegradedRecoveryFeedback::Failed { message }) => {
                assert!(
                    message.contains("Audio engine bridge is unavailable:"),
                    "unexpected failure message: {message}"
                );
            }
            other => panic!("expected Failed feedback, got {other:?}"),
        }
    });

    // 2. Recovery path: remove invalid TOML so reinit attaches to a daemon started with the
    //    defaults in memory, without creating config.toml (root ADR 0226).
    fs::remove_file(&cfg_path).unwrap();
    view.update(cx, |app, _cx| {
        assert!(app.trigger_degraded_action(DegradedAction::RetryAudioIo));
        assert!(matches!(
            app.degraded_diagnosis_modal.feedback,
            Some(DegradedRecoveryFeedback::InProgress { .. })
        ));
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let done = view.update(cx, |app, _cx| {
            let _ = app.tick_loading();
            !app.is_bridge_reinit_in_progress()
        });
        if done {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "recovery reinit timed out"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    cx.update(|_window, app| {
        let model = view.read(app);
        assert!(
            !cfg_path.exists(),
            "recovery reinit must not auto-create config.toml"
        );
        assert_eq!(model.desired_config.monitor_device, None);
        assert_eq!(
            monitor_output_label(&model.desired_config, &model.catalog_snapshot).text,
            "None",
            "Monitor Out must follow the configuration after recovery"
        );
        assert_ne!(
            model.current_degraded_diagnosis().headline,
            "Audio is stopped"
        );
        assert!(
            matches!(
                model.degraded_diagnosis_modal.feedback,
                Some(DegradedRecoveryFeedback::Succeeded { .. })
            ),
            "expected Succeeded feedback, got {:?}",
            model.degraded_diagnosis_modal.feedback
        );
    });

    let _ = fs::remove_dir_all(&root);
}
