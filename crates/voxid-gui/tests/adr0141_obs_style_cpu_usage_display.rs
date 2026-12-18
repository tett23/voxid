//! Unit and GPUI integration tests for ADR 0141 (OBS-style process CPU usage display).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{AppContext, VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;
use voxid_gui::cpu_usage::format_audio_status_label;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0141-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    cfg
}

#[gpui::test]
fn adr0141_a1_a2_status_bar_formats_and_omits_cpu_usage(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a1-a2");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let label_without_cpu = window
        .update(&mut vcx, |app, _window, _cx| {
            assert_eq!(app.state.cpu_usage_pct, None);
            format_audio_status_label("ACTIVE", &app.state.audio_status, app.state.cpu_usage_pct)
        })
        .unwrap();
    assert!(!label_without_cpu.contains("CPU:"));

    let bounds_without_cpu = vcx
        .debug_bounds("audio-status-label")
        .expect("audio-status-label must be rendered without CPU usage");

    let label_with_cpu = window
        .update(&mut vcx, |app, _window, cx| {
            app.state.cpu_usage_pct = Some(3.2);
            cx.notify();
            format_audio_status_label("ACTIVE", &app.state.audio_status, app.state.cpu_usage_pct)
        })
        .unwrap();
    vcx.run_until_parked();

    assert!(label_with_cpu.ends_with(" | CPU: 3.2%"));
    let bounds_with_cpu = vcx
        .debug_bounds("audio-status-label")
        .expect("audio-status-label must be rendered with CPU usage");
    assert!(
        bounds_with_cpu.size.width > bounds_without_cpu.size.width,
        "audio-status-label width ({:?}) must grow when CPU: 3.2% is appended ({:?})",
        bounds_with_cpu.size.width,
        bounds_without_cpu.size.width,
    );
}

#[gpui::test]
fn adr0141_a4_tick_ui_samples_cpu_usage_at_one_hz(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a4");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));

    app.update(cx, |this, _cx| {
        this.detach_bridge_for_test();
        assert_eq!(this.state.cpu_usage_pct, None);

        this.set_now_ms_override_for_test(Some(0));
        let _ = this.tick_ui();
        assert_eq!(
            this.state.cpu_usage_pct, None,
            "initial baseline sample must leave cpu_usage_pct as None"
        );

        this.set_now_ms_override_for_test(Some(500));
        let _ = this.tick_ui();
        assert_eq!(
            this.state.cpu_usage_pct, None,
            "sampling before 1000 ms must be skipped"
        );

        this.set_now_ms_override_for_test(Some(1_000));
        let dirty = this.tick_ui();
        assert!(
            dirty,
            "tick_ui must request redraw when cpu_usage_pct appears"
        );
        let pct = this
            .state
            .cpu_usage_pct
            .expect("cpu_usage_pct must be updated after 1000 ms");
        assert!(pct.is_finite() && (0.0..=100.0).contains(&pct));
    });
}
