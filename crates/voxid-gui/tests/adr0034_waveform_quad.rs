//! Waveform GPU quad rendering tests for ADR 0034 (I3, A3)
//! (docs/adr/0034-metering-silence-skip-and-waveform-quad-rendering.md).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid::ui_state::{ChannelId, WaveformBucket};
use voxid_gui::app::VoxidApp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0034-gui-{label}-{}-{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn extract_fn_body<'a>(src: &'a str, fn_sig: &str) -> &'a str {
    let start = src
        .find(fn_sig)
        .unwrap_or_else(|| panic!("missing function signature `{fn_sig}`"));
    let rest = &src[start..];
    let brace_open = rest.find('{').expect("missing opening brace");
    let mut depth = 0_usize;
    for (idx, ch) in rest[brace_open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &rest[..=brace_open + idx];
                }
            }
            _ => {}
        }
    }
    panic!("unclosed function body for `{fn_sig}`");
}

#[gpui::test]
fn adr0034_i3_a3_waveform_quad_rendering_compiles_for_native_and_wasm(
    cx: &mut gpui::TestAppContext,
) {
    // 1. Structural verification (I3, A3): paint_waveform_canvas and render_vertical_stereo_meters
    //    must use window.paint_quad only and must not use PathBuilder or paint_path.
    let app_rs = include_str!("../src/app/views/waveform.rs");
    let waveform_fn = extract_fn_body(app_rs, "pub(in crate::app) fn paint_waveform_canvas(");
    assert!(
        waveform_fn.contains("window.paint_quad("),
        "paint_waveform_canvas must paint via window.paint_quad"
    );
    assert!(
        !waveform_fn.contains("PathBuilder") && !waveform_fn.contains("paint_path"),
        "paint_waveform_canvas must not use PathBuilder or paint_path"
    );

    let vertical_fn = extract_fn_body(
        app_rs,
        "pub(in crate::app) fn render_vertical_stereo_meters(",
    );
    assert!(
        vertical_fn.contains("paint_quad") || vertical_fn.contains("paint_meter_bar_segments"),
        "render_vertical_stereo_meters must use quad-based meter rendering"
    );
    assert!(
        !vertical_fn.contains("PathBuilder") && !vertical_fn.contains("paint_path"),
        "render_vertical_stereo_meters must not use PathBuilder or paint_path"
    );

    // 2. Runtime smoke test with empty & multi-bucket waveform state in GPUI TestAppContext.
    let dir = temp_dir("a3");
    let cfg_path = dir.join("config.toml");
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    save_config(&cfg_path, &cfg).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));
    app.update(cx, |this, _cx| {
        this.detach_bridge_for_test();
        for seq in 1..=8 {
            let amp = (seq as f32) * 0.1;
            assert!(this.push_waveform_bucket_for_test(WaveformBucket {
                channel_id: ChannelId(0),
                seq,
                peak_l_linear: amp,
                peak_r_linear: amp * 0.8,
                rms_l_linear: amp * 0.5,
                rms_r_linear: amp * 0.4,
                true_peak_dbtp: -6.0,
                lufs_momentary: -14.0,
                clipped: false,
            }));
        }
        assert!(this.tick_waveform());
        let len = this
            .state
            .histories
            .get(&ChannelId(0))
            .map_or(0, |h| h.buckets.len());
        assert_eq!(len, 8);
    });
}
