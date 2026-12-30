//! Integration tests for ADR 0111: GuiEngineBridge driver recovery, warning surfacing,
//! and normalized ChannelId selection in `add_picked_input` (I1, I4, A1, A2, A4).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

use gpui::{VisualTestContext, px, size};
use voxid::config::{InputDevice, InputSourceKind, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, SelectionTarget};
use voxid_gui::app::VoxidApp;
#[cfg(target_os = "macos")]
use voxid_gui::bridge::GuiEngineBridge;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = PathBuf::from("/tmp").join(format!("vx111-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("runtime")).unwrap();
    dir
}

#[cfg(target_os = "macos")]
fn missing_output_config(uid: &str) -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.audio.buffer_frames = 256;
    let mut inp = InputDevice::new("in-1", "Virtual In");
    inp.source_kind = InputSourceKind::Virtual;
    cfg.inputs.push(inp);
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg.monitor_device = Some(uid.to_string());
    cfg
}

/// Waits for the daemon, which reports on its devices after it has answered (root ADR 0278).
#[cfg(target_os = "macos")]
fn finish_change(bridge: &mut GuiEngineBridge) {
    bridge.finish_background_commit_for_test().unwrap();
    let _ = bridge.refresh_io_diagnostics();
}

#[cfg(target_os = "macos")]
#[test]
fn adr0111_i1_bridge_driver_start_failure_recovers_graph_and_records_warning() {
    let dir = temp_dir("bridge-recovery");
    let config_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    save_config(
        &config_path,
        &missing_output_config("nonexistent-voxid-output-uid-adr0111"),
    )
    .expect("save config");

    // 1. startup()
    let mut bridge = GuiEngineBridge::startup_for_test(config_path, runtime_dir)
        .expect("bridge startup must succeed");
    assert!(
        bridge.is_timer_fallback_active(),
        "startup failure must fall back to TimerFallback"
    );
    assert!(bridge.is_audio_degraded());
    assert!(bridge.status().running);
    let startup_warnings = bridge.take_warnings();
    assert!(
        !startup_warnings.is_empty(),
        "startup must surface driver start failure warning"
    );
    let deadline = Instant::now() + Duration::from_millis(500);
    let mut bucket_count = 0usize;
    while Instant::now() < deadline {
        bridge.drain_waveform_buckets(|_| bucket_count += 1);
        if bucket_count > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        bucket_count > 0,
        "waveform buckets must continue supplying in TimerFallback (got {bucket_count})"
    );

    // 2. update_buffer_frames() via set_buffer_frames()
    bridge
        .set_buffer_frames(128)
        .expect("set_buffer_frames must succeed via fallback");
    finish_change(&mut bridge);
    assert!(bridge.is_timer_fallback_active());
    let update_warnings = bridge.take_warnings();
    assert!(
        !update_warnings.is_empty(),
        "update_buffer_frames must surface driver start failure warning"
    );

    // 3. spawn_monitor_driver_restart() + poll_monitor_device_switch()
    bridge
        .set_monitor_device(Some("nonexistent-voxid-output-uid-adr0111-2".to_string()))
        .expect("set_monitor_device");
    finish_change(&mut bridge);
    let deadline = Instant::now() + Duration::from_secs(5);
    while bridge.is_monitor_device_switch_in_progress() && Instant::now() < deadline {
        if bridge.poll_monitor_device_switch() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !bridge.is_monitor_device_switch_in_progress(),
        "monitor switch should complete within timeout"
    );
    assert!(bridge.is_timer_fallback_active());
    let monitor_warnings = bridge.take_warnings();
    assert!(
        !monitor_warnings.is_empty(),
        "monitor device switch must surface driver start failure warning"
    );

    // 4. apply_structural_config_impl() via add_input_from_source()
    bridge
        .add_input_from_source("in-2", "Virtual In 2", InputSourceKind::Virtual, None, None)
        .expect("add_input_from_source -> apply_structural_config_impl");
    finish_change(&mut bridge);
    assert!(bridge.is_timer_fallback_active());
    let reload_warnings = bridge.take_warnings();
    assert!(
        !reload_warnings.is_empty(),
        "apply_structural_config_impl must surface driver start failure warning"
    );

    let _ = bridge.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[gpui::test]
fn adr0111_i4_add_picked_input_selects_normalized_index_by_str_id(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("picked-input");
    let config_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");

    // Pre-populate 9 inputs (`in-2` plus 8 `z-*` inputs) so next_unique_input_id() returns `"in-10"`,
    // which sorts BEFORE `"in-2"` and `"z-*"` after VoxidConfig::normalized().
    let mut cfg = VoxidConfig::default();
    let mut in2 = InputDevice::new("in-2", "Existing Mic");
    in2.source_kind = InputSourceKind::Virtual;
    cfg.inputs.push(in2);
    for i in 1..=8 {
        let mut z = InputDevice::new(format!("z-{i}"), format!("Z {i}"));
        z.source_kind = InputSourceKind::Virtual;
        cfg.inputs.push(z);
    }
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&config_path, &cfg).expect("save config");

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
        .update(&mut vcx, |app, _window, _cx| {
            app.add_picked_input("Picked In", InputSourceKind::Virtual, None, None);
            let inputs = &app
                .bridge_for_test()
                .expect("bridge present")
                .config()
                .inputs;
            assert_eq!(inputs.len(), 10);
            assert_eq!(inputs[0].id, "in-10");
            assert_eq!(inputs[1].id, "in-2");
            assert_eq!(
                app.state.selected_target,
                Some(SelectionTarget::Channel(ChannelId(0))),
                "selected_target must follow str_id (`in-10` -> index 0), not inputs.len() - 1"
            );
        })
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn adr0111_gui_surfaces_driver_failure_banner_instead_of_silent_active(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("gui-banner");
    let config_path = dir.join("config.toml");
    let runtime_dir = dir.join("runtime");
    save_config(
        &config_path,
        &missing_output_config("nonexistent-voxid-output-uid-adr0111-gui"),
    )
    .expect("save config");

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
        .update(&mut vcx, |app, _window, _cx| {
            assert!(
                app.last_error.is_some(),
                "VoxidApp must surface driver startup fallback warning in last_error"
            );
        })
        .unwrap();
    assert!(
        vcx.debug_bounds("top-bar-error-banner").is_some(),
        "top-bar-error-banner must be visible when driver startup falls back"
    );

    let _ = fs::remove_dir_all(&dir);
}
