//! Integration tests for delayed hover tooltips (ADR 0081: I1..I3, A3).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::AppContext;
use voxid::config::{InputDevice, OutputDevice, VoxidConfig};
use voxid::fs::save_config;
use voxid_gui::app::VoxidApp;
use voxid_gui::tooltip::{
    TOOLTIP_HOVER_DELAY_MS, TooltipPhase, abbreviated_control_tooltip, context_abbreviated_tooltip,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voxid-adr0081-gui-{label}-{}-{n}",
        std::process::id()
    ));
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

#[gpui::test]
fn adr0081_i1_i2_i3_a3_voxid_app_tick_ui_hover_integration(cx: &mut gpui::TestAppContext) {
    let dir = temp_dir("a3");
    let cfg_path = dir.join("config.toml");
    save_config(&cfg_path, &sample_config()).unwrap();

    let app = cx.new(|cx| VoxidApp::new_with_config_and_runtime_dir_for_test(cx, cfg_path, dir));

    app.update(cx, |this, _cx| {
        this.detach_bridge_for_test();
        // The clock moves only by hand, so that the periodic CPU sample requests no redraw.
        let mut now_ms = 10_000;
        this.set_now_ms_override_for_test(Some(now_ms));
        let _ = this.tick_waveform();

        // 1. Idle (unhovered) tick_ui() must continuously return false (zero redraws).
        for _ in 0..5 {
            assert!(!this.tick_ui(), "idle tick_ui() must not request redraw");
        }
        assert_eq!(this.visible_tooltip(), None);

        // 2. Hovering a non-abbreviated control must not enter Pending or trigger redraws.
        assert!(!this.begin_tooltip_hover(
            "settings-toggle",
            abbreviated_control_tooltip("Settings"),
            100.0,
            40.0,
        ));
        assert_eq!(this.tooltip_state.phase(), &TooltipPhase::Hidden);
        assert!(!this.tick_ui());
        assert_eq!(this.visible_tooltip(), None);

        // 3. Hovering an abbreviated control enters Pending without immediate redraw.
        let solo = context_abbreviated_tooltip("ch-solo-0", "S");
        assert!(!this.begin_tooltip_hover("ch-solo-0", solo, 120.0, 80.0));
        assert!(matches!(
            this.tooltip_state.phase(),
            TooltipPhase::Pending { .. }
        ));
        assert!(!this.tick_ui(), "must stay hidden before 450 ms");
        assert_eq!(this.visible_tooltip(), None);

        // 4. After 450 ms elapses, tick_ui() transitions to Visible and returns true.
        now_ms += TOOLTIP_HOVER_DELAY_MS;
        this.set_now_ms_override_for_test(Some(now_ms));
        assert!(
            this.tick_ui(),
            "tick_ui() must return true when 450 ms delay completes"
        );
        let (content, ax, ay) = this
            .visible_tooltip()
            .expect("tooltip must be visible after 450 ms");
        assert_eq!(content.title, "Channel Solo");
        assert_eq!((ax, ay), (120.0, 80.0));

        // 5. Steady Visible tick_ui() returns false.
        assert!(!this.tick_ui());

        // 6. Mouse-down / drag / Esc dismiss() hides immediately and returns true,
        //    then idle tick_ui() returns false again.
        assert!(this.dismiss_tooltip());
        assert_eq!(this.visible_tooltip(), None);
        assert!(!this.tick_ui());

        // 7. Re-hovering and end_hover() before 450 ms cancels cleanly.
        let duck = context_abbreviated_tooltip("ch-duck-0", "D");
        assert!(!this.begin_tooltip_hover("ch-duck-0", duck, 140.0, 80.0));
        assert!(!this.end_tooltip_hover("ch-duck-0"));
        assert_eq!(this.tooltip_state.phase(), &TooltipPhase::Hidden);
        now_ms += TOOLTIP_HOVER_DELAY_MS;
        this.set_now_ms_override_for_test(Some(now_ms));
        assert!(!this.tick_ui());
        assert_eq!(this.visible_tooltip(), None);
    });
}
