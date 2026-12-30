//! Integration tests for ADR 0087: Non-blocking buffer frame switch & error recovery (I1..I3, A1..A3).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::{VisualTestContext, px, size};
use voxid::config::{HowlingProtectionMode, InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::io::PlatformAudioIoDriver;
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::{BufferSwitchOutcome, GuiEngineBridge};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from("/tmp").join(format!("vx87-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("runtime")).unwrap();
    dir
}

fn sample_config(buffer_frames: u32) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = buffer_frames;
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg
}

fn click_selector(vcx: &mut VisualTestContext, selector: &'static str) {
    let pos = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing debug_bounds for `{selector}`"))
        .center();
    vcx.simulate_mouse_move(pos, None, gpui::Modifiers::default());
    vcx.simulate_click(pos, gpui::Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
fn adr0087_i1_a1_async_buffer_switch_nonblocking_and_double_click_guard(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("async-guard");
    let config_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    save_config(&config_path, &sample_config(256)).expect("save config");

    let window = cx.open_window(size(px(1280.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            config_path.clone(),
            runtime_dir.clone(),
        )
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (tx, rx) = mpsc::channel::<BufferSwitchOutcome>();
    let t0 = Instant::now();
    window
        .update(&mut vcx, |app, _window, _cx| {
            app.set_now_ms_override_for_test(Some(1_000));
            app.inject_buffer_switch_rx_for_test(128, rx);
            // Re-invoking while in progress must be ignored without increasing active_count.
            let count_before = app.state.loading_tracker.active_count();
            app.apply_buffer_frames(64);
            assert_eq!(app.state.loading_tracker.active_count(), count_before);
            assert!(app.is_buffer_switch_in_progress());
        })
        .unwrap();
    assert!(t0.elapsed() < Duration::from_millis(200));

    // < 500 ms: spinner hidden, tick_loading returns false
    window
        .update(&mut vcx, |app, _window, _cx| {
            app.set_now_ms_override_for_test(Some(1_300));
            assert!(!app.tick_loading());
            assert!(!app.state.loading_tracker.is_spinner_visible(1_300));
        })
        .unwrap();

    // >= 500 ms: spinner visible, tick_loading returns true
    window
        .update(&mut vcx, |app, _window, _cx| {
            app.set_now_ms_override_for_test(Some(1_600));
            assert!(app.tick_loading());
            assert!(app.state.loading_tracker.is_spinner_visible(1_600));
        })
        .unwrap();

    vcx.run_until_parked();
    // Buffer presets live in Settings -> Audio (ADR 0201).
    window
        .update(&mut vcx, |app, _window, cx| {
            app.open_settings_panel();
            app.set_settings_tab(voxid_gui::app::SettingsTab::Audio);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    // All buffer-preset-* buttons are disabled while in progress; clicking does nothing.
    for selector in [
        "buffer-preset-64",
        "buffer-preset-128",
        "buffer-preset-256",
        "buffer-preset-512",
    ] {
        click_selector(&mut vcx, selector);
    }
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.is_buffer_switch_in_progress());
            assert_eq!(app.buffer_switch_target_frames, Some(128));
        })
        .unwrap();

    // Finish by dropping sender.
    drop(tx);
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.tick_loading());
            assert!(!app.is_buffer_switch_in_progress());
            assert_eq!(app.buffer_switch_target_frames, None);
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0087_i1_i2_a1_a2_real_worker_switch_and_adr0072_persistence(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("real-worker");
    let config_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    save_config(&config_path, &sample_config(256)).expect("save config");

    let window = cx.open_window(size(px(1280.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            config_path.clone(),
            runtime_dir.clone(),
        )
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    window
        .update(&mut vcx, |app, _window, cx| {
            app.open_settings_panel();
            app.set_settings_tab(voxid_gui::app::SettingsTab::Audio);
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();

    // Edit another setting before the switch so pending_save == true when it runs. The
    // edit is saved together with the switch, after the daemon has applied it (root ADR 0278).
    window
        .update(&mut vcx, |app, _window, _cx| {
            if let Some(bridge) = app.bridge_mut() {
                bridge
                    .set_howling_protection_mode(HowlingProtectionMode::AutoDisable)
                    .expect("set_howling_protection_mode");
                assert!(bridge.pending_save());
            }
        })
        .unwrap();
    click_selector(&mut vcx, "buffer-preset-128");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut completed = false;
    while Instant::now() < deadline {
        let done = window
            .update(&mut vcx, |app, _window, _cx| {
                let _ = app.tick_ui_outcome();
                !app.is_buffer_switch_in_progress()
                    && !app.is_applying_changes()
                    && app.state.audio_status.block_size_frames == 128
            })
            .unwrap();
        if done {
            completed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(completed, "real worker buffer switch timed out");

    window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.audio_status.block_size_frames, 128);
            assert_eq!(app.last_error, None);
            let bridge = app.bridge().expect("bridge");
            assert!(!bridge.pending_save());
        })
        .unwrap();

    let persisted = VoxidConfig::from_toml_str(
        &fs::read_to_string(&config_path).expect("read persisted config"),
    )
    .expect("parse config");
    assert_eq!(persisted.audio.buffer_frames, 128);
    assert_eq!(
        persisted.howling_guard.mode,
        HowlingProtectionMode::AutoDisable
    );

    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0087_i3_a3_error_disconnected_device_and_disconnect_recovery(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("error-recovery");
    let config_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    save_config(&config_path, &sample_config(256)).expect("save config");

    let window = cx.open_window(size(px(1280.0), px(800.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(
            cx,
            config_path.clone(),
            runtime_dir.clone(),
        )
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // 1. Invalid values (100, 0, 8192) -> no worker started, last_error set
    for invalid in [100_u32, 0, 8192] {
        window
            .update(&mut vcx, |app, _window, _cx| {
                app.apply_buffer_frames(invalid);
                assert!(!app.is_buffer_switch_in_progress());
                assert_eq!(app.state.loading_tracker.active_count(), 0);
                assert!(app.last_error.is_some());
            })
            .unwrap();
    }

    // 2. RolledBack outcome -> last_error set, top-bar-error-banner visible, config not overwritten
    let (tx_rb, rx_rb) = mpsc::channel();
    window
        .update(&mut vcx, |app, _window, _cx| {
            app.inject_buffer_switch_rx_for_test(128, rx_rb);
        })
        .unwrap();
    let fallback_driver = PlatformAudioIoDriver::new(256);
    tx_rb
        .send(BufferSwitchOutcome::RolledBack {
            restored_frames: 256,
            driver: Some(fallback_driver),
            error: "mock missing output device".to_string(),
        })
        .expect("send RolledBack");

    window
        .update(&mut vcx, |app, _window, cx| {
            assert!(app.tick_loading());
            assert!(!app.is_buffer_switch_in_progress());
            assert_eq!(app.state.loading_tracker.active_count(), 0);
            assert!(
                app.last_error
                    .as_deref()
                    .is_some_and(|e| e.contains("mock missing output device"))
            );
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("top-bar-error-banner").is_some());

    let persisted =
        VoxidConfig::from_toml_str(&fs::read_to_string(&config_path).expect("read config"))
            .expect("parse config");
    assert_eq!(persisted.audio.buffer_frames, 256);

    // 3. Disconnected outcome -> clears in-progress and sets last_error
    let (tx_dc, rx_dc) = mpsc::channel();
    window
        .update(&mut vcx, |app, _window, _cx| {
            app.inject_buffer_switch_rx_for_test(512, rx_dc);
        })
        .unwrap();
    drop(tx_dc);
    window
        .update(&mut vcx, |app, _window, _cx| {
            assert!(app.tick_loading());
            assert!(!app.is_buffer_switch_in_progress());
            assert_eq!(app.state.loading_tracker.active_count(), 0);
            assert!(app.last_error.is_some());
        })
        .unwrap();

    // 4. Bridge shutdown after a switch flushes the pending save
    let dir2 = temp_dir("shutdown-flush");
    let config_path2 = dir2.join("config.toml");
    let runtime_dir2 = dir2.join("runtime");
    save_config(&config_path2, &sample_config(256)).expect("save config2");
    let mut bridge = GuiEngineBridge::startup_for_test(config_path2.clone(), runtime_dir2)
        .expect("startup bridge");
    bridge
        .set_howling_protection_mode(HowlingProtectionMode::AutoDisable)
        .expect("mark pending");
    assert!(bridge.pending_save());
    // The attached daemon applies the switch synchronously; the GUI holds no worker
    // (root ADR 0226).
    let started = bridge
        .begin_buffer_frames_switch(128)
        .expect("begin switch");
    assert!(!started);
    assert!(!bridge.has_pending_buffer_switch());
    bridge.shutdown().expect("shutdown after switch");
    assert!(!bridge.has_pending_buffer_switch());

    let reloaded =
        VoxidConfig::from_toml_str(&fs::read_to_string(&config_path2).expect("read config2"))
            .expect("parse config2");
    assert_eq!(
        reloaded.howling_guard.mode,
        HowlingProtectionMode::AutoDisable
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dir2);
}
