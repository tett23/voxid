//! The width of the audio status pill does not follow its numbers (ADR 0141, root ADR 0201).

#![cfg(not(target_arch = "wasm32"))]

use gpui::{TestAppContext, px, size};
use voxid_gui::app::VoxidApp;
use voxid_gui::bridge::TestDaemon;

#[gpui::test]
fn numbers_do_not_move_the_status_pill(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("vxpill-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (config_path, runtime_dir) = (dir.join("config.toml"), dir.join("run"));
    voxid::fs::save_config(&config_path, &voxid::config::VoxidConfig::default()).unwrap();
    let daemon = TestDaemon::start(&config_path, &runtime_dir).unwrap();
    let (app, cx) = cx.add_window_view(|_window, cx| {
        VoxidApp::new_with_config_and_runtime_dir_for_test(cx, config_path, runtime_dir)
    });
    for width in [1360.0, 320.0] {
        for scale in [1.0, 2.0] {
            cx.simulate_resize(size(px(width), px(860.0)));
            let mut seen = Vec::new();
            for latency_ms in [5.0, 23.0, 123.0] {
                for cpu in [0.5, 12.3, 100.0] {
                    app.update(cx, |app, cx| {
                        app.set_ui_text_scale(scale);
                        app.state.audio_status.running = true;
                        app.state.audio_status.sample_rate_hz = 48_000;
                        app.state.audio_status.block_size_frames = 512;
                        app.last_error = Some("test degraded status".into());
                        app.state.audio_status.estimated_latency_ms = latency_ms;
                        app.state.cpu_usage_pct = Some(cpu);
                        assert_eq!(
                            app.compact_audio_status().latency_ms,
                            Some(format!("{latency_ms:.1}")),
                        );
                        cx.notify();
                    });
                    cx.run_until_parked();
                    let pill = cx.debug_bounds("audio-status-label").unwrap();
                    let after_numbers = cx.debug_bounds("audio-status-fix-cue").unwrap();
                    let row = cx.debug_bounds("top-bar-status-row").unwrap();
                    assert!(pill.right() <= row.right(), "{width} at {scale}: {pill:?}");
                    seen.push((pill, after_numbers));
                }
            }
            assert!(
                seen.iter().all(|bounds| *bounds == seen[0]),
                "{width} at {scale}: {seen:#?}"
            );
        }
    }
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}
