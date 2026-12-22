//! Tests for root ADR 0228: the engine IO pump runs on its own timer, independent of the UI tick
//! and of window visibility (`I2`..`I4`). `I1` is checked by the `rg` command in the ADR.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::{AppContext, Entity, TestAppContext};
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;
use voxid_gui::app::lifecycle::ENGINE_IO_PUMP_INTERVAL_MS;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("voxid-adr0228-{label}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_config() -> VoxidConfig {
    let mut cfg = VoxidConfig::default();
    cfg.inputs.push(InputDevice::new("mic", "Mic"));
    cfg.outputs.push(OutputDevice::new("main", "Main"));
    cfg
}

fn new_app(cx: &mut TestAppContext, label: &str) -> Entity<VoxidApp> {
    let dir = temp_dir(label);
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();
    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));
    // Let the spawned timer loops register their first timers at the current virtual time.
    cx.run_until_parked();
    app
}

fn advance(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

fn pump_count(cx: &mut TestAppContext, app: &Entity<VoxidApp>) -> u64 {
    app.read_with(cx, |this, _| this.engine_io_pump_count())
}

#[gpui::test]
fn adr0228_i2_pump_runs_every_interval_while_visible(cx: &mut TestAppContext) {
    let app = new_app(cx, "visible");
    assert!(app.read_with(cx, |this, _| this.resident().is_visible()));

    // n = 0: no clock advance, no pump.
    let start = pump_count(cx, &app);
    assert_eq!(start, 0);

    // One millisecond short of the interval: still no pump.
    advance(cx, ENGINE_IO_PUMP_INTERVAL_MS - 1);
    assert_eq!(pump_count(cx, &app), start);

    // Exactly one interval in total: one pump.
    advance(cx, 1);
    assert_eq!(pump_count(cx, &app), start + 1);
}

#[gpui::test]
fn adr0228_i2_pump_runs_while_window_hidden(cx: &mut TestAppContext) {
    let app = new_app(cx, "hidden");
    app.update(cx, |this, _| this.resident_mut_for_test().hide());

    let before = pump_count(cx, &app);
    advance(cx, 10 * ENGINE_IO_PUMP_INTERVAL_MS);
    assert_eq!(pump_count(cx, &app), before + 10);

    // Bridge missing (startup failure): the pump still counts and does not panic.
    app.update(cx, |this, _| this.detach_bridge_for_test());
    let before = pump_count(cx, &app);
    advance(cx, ENGINE_IO_PUMP_INTERVAL_MS);
    assert_eq!(pump_count(cx, &app), before + 1);
}

#[gpui::test]
fn adr0228_i3_ticks_do_not_pump(cx: &mut TestAppContext) {
    let app = new_app(cx, "ticks");
    for visible in [true, false] {
        app.update(cx, |this, _| {
            if visible {
                this.resident_mut_for_test().show();
            } else {
                this.resident_mut_for_test().hide();
            }
            let before = this.engine_io_pump_count();
            for _ in 0..10 {
                let _ = this.tick_ui();
            }
            for _ in 0..10 {
                let _ = this.tick_waveform();
            }
            assert_eq!(
                this.engine_io_pump_count(),
                before,
                "ticks must not pump (window_visible = {visible})"
            );
        });
    }
}

fn extract_fn_body<'a>(src: &'a str, fn_sig: &str) -> &'a str {
    let start = src
        .find(fn_sig)
        .unwrap_or_else(|| panic!("missing function signature `{fn_sig}`"));
    let brace_open = start
        + src[start..]
            .find('{')
            .unwrap_or_else(|| panic!("missing opening brace for `{fn_sig}`"));
    let mut depth = 0usize;
    for (idx, ch) in src[brace_open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &src[brace_open..=brace_open + idx];
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced braces for `{fn_sig}`");
}

#[test]
fn adr0228_i4_pump_interval_is_33ms() {
    assert_eq!(ENGINE_IO_PUMP_INTERVAL_MS, 33);

    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/app/lifecycle.rs");
    let src = fs::read_to_string(&path).unwrap();
    let body = extract_fn_body(&src, "fn spawn_engine_io_pump(");
    assert!(
        body.contains("ENGINE_IO_PUMP_INTERVAL_MS"),
        "spawn_engine_io_pump must build its wait from ENGINE_IO_PUMP_INTERVAL_MS"
    );
    assert!(
        !body.contains("UI_TICK_INTERVAL_MS"),
        "spawn_engine_io_pump must not use UI_TICK_INTERVAL_MS"
    );
}
