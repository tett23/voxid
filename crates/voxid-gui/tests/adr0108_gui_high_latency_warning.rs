//! GUI integration tests for ADR 0108 A2: high monitor device latency warning
//! in top-bar-status-row (docs/adr/0108-latency-reduction-and-dsp-bottleneck-optimization.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{VisualTestContext, px, size};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0108-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[gpui::test]
fn adr0108_a2_gui_displays_high_monitor_latency_warning_above_threshold(
    cx: &mut gpui::TestAppContext,
) {
    let dir = temp_dir("high-latency");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("in-1", "Mic 1"));
    cfg.outputs.push(OutputDevice::new("out-1", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let window = cx.open_window(size(px(1360.0), px(860.0)), |_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // At threshold (480 frames @ 48000 Hz = 10.0 ms): warning must not appear.
    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.audio_status.sample_rate_hz = 48_000;
            app.state.audio_status.latency_metrics.device_latency_frames = 480;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("top-bar-high-latency-warning").is_none(),
        "warning must not appear at 480 frames (10.0 ms)"
    );

    // Above threshold (7680 frames @ 48000 Hz = 160.0 ms): warning must appear.
    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.audio_status.sample_rate_hz = 48_000;
            app.state.audio_status.latency_metrics.device_latency_frames = 7680;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("top-bar-high-latency-warning").is_some(),
        "warning must appear when device_latency_frames > sample_rate_hz / 100"
    );

    // Switching back to wired low-latency device (64 frames): warning disappears.
    window
        .update(&mut vcx, |app, _window, cx| {
            app.state.audio_status.latency_metrics.device_latency_frames = 64;
            cx.notify();
        })
        .unwrap();
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("top-bar-high-latency-warning").is_none(),
        "warning must disappear when switching to a low-latency device"
    );
}
